use super::*;
use crate::app::data_directory::prepare_session;
use crate::infrastructure::repository::clipboard_repo::deletion::{delete_history, undo_deletion};
use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex, RwLock};

fn database(data: &Path) -> (Arc<Mutex<rusqlite::Connection>>, SqliteClipboardRepository) {
    let conn = crate::database::init_db(data.join("clipboard.db").to_str().unwrap()).unwrap();
    let conn = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(conn.clone());
    (conn, repo)
}

fn capture_session_image(data: &Path) -> ClipboardEntry {
    prepare_session(data).unwrap();
    let mut entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
        "id": -1, "content_type": "image", "content": "", "source_app": "Preview",
        "timestamp": 10, "created_at": 10, "preview": "", "is_pinned": false,
    })).unwrap();
    let bytes = include_bytes!("../../../../icons/tray-icon.png").to_vec();
    capture_image_with_dimensions(
        &mut entry,
        Some((bytes, "png".into())),
        &session_storage_root(data),
        &mut PendingAttachments::default(),
    ).unwrap();
    assert!(Path::new(&entry.content).is_file());
    entry
}

#[test]
fn next_capture_after_undo_trims_all_excess_entries_and_releases_their_images() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let (conn, repo) = database(data);
    let mut entries = VecDeque::new();
    let mut image = capture_session_image(data);
    let mut removals = Vec::new();
    image.id = 0;
    update_session_after_capture(&mut entries, &mut image, false, &mut removals);
    let text = |index: i64| serde_json::from_value::<ClipboardEntry>(serde_json::json!({
        "id": 0, "content_type": "text", "content": format!("line {index}"), "source_app": "Notes",
        "timestamp": index, "created_at": index, "preview": "", "is_pinned": false,
    })).unwrap();
    for index in 1..500 {
        update_session_after_capture(&mut entries, &mut text(index), false, &mut removals);
    }
    let pending = delete_history(&conn.lock().unwrap(), &mut entries, None).unwrap().unwrap();
    assert_eq!(pending.pending.count, 500);
    for index in 500..510 {
        update_session_after_capture(&mut entries, &mut text(index), false, &mut removals);
    }
    undo_deletion(&repo, &conn.lock().unwrap(), &mut entries, None).unwrap();
    assert_eq!(entries.len(), 510);
    assert!(removals.is_empty());

    let mut repeated = entries.clone();
    let mut current = image.clone();
    current.id = 0;
    update_session_after_capture(&mut repeated, &mut current, false, &mut removals);
    assert_eq!(repeated.len(), 500);
    assert_eq!(repeated[0].id, image.id);
    assert_eq!(removals, entries.iter().skip(1).take(10).map(EntryIdentity::from_entry).collect::<Vec<_>>());

    removals.clear();
    let mut next = text(510);
    let expected: Vec<_> = entries.iter().take(11).map(EntryIdentity::from_entry).collect();
    update_session_after_capture(&mut entries, &mut next, false, &mut removals);
    assert_eq!(entries.len(), 500);
    assert_eq!(entries.back().unwrap().id, next.id);
    assert_eq!(removals, expected);
    assert!(entries.iter().all(|item| !removals.contains(&EntryIdentity::from_entry(item))));
    let published = std::cell::RefCell::new(Vec::new());
    crate::app::commands::history_cmd::publish_capture(
        &next, data, &removals, |id| published.borrow_mut().push(id),
        |listed| assert_eq!(listed.id, next.id),
    );
    assert_eq!(published.into_inner(), expected);
    let session = SessionHistory(RwLock::new(entries));
    sweep_session_attachments(&repo, data, Some(&session), || Some(Vec::new())).unwrap();
    assert!(!Path::new(&image.content).exists());
}

#[test]
fn exit_releases_session_images_even_during_the_undo_period() {
    for undoable in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let image = capture_session_image(data);
        let path = PathBuf::from(&image.content);
        let (conn, repo) = database(data);
        let mut entries = VecDeque::from([image]);
        if undoable {
            delete_history(&conn.lock().unwrap(), &mut entries, None).unwrap().unwrap();
        }
        let session = SessionHistory(RwLock::new(entries));
        sweep_session_attachments(&repo, data, Some(&session), || panic!("image still in use")).unwrap();
        assert!(path.exists());
        sweep_session_attachments(&repo, data, None, || Some(Vec::new())).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
    }
}

#[test]
fn exit_keeps_stored_pending_and_favorite_references_and_leaves_permanent_cleanup_queued() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let unreferenced = PathBuf::from(capture_session_image(data).content);
    let folder = unreferenced.parent().unwrap();
    let active = folder.join("active.png");
    let deleted = folder.join("deleted.png");
    let favorite = folder.join("favorite.png");
    let queued = data.join("attachments/queued.png");
    fs::create_dir(data.join("attachments")).unwrap();
    for file in [&active, &deleted, &favorite, &queued] {
        fs::copy(&unreferenced, file).unwrap();
    }
    let (conn, repo) = database(data);
    {
        let conn = conn.lock().unwrap();
        conn.execute(
            "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,is_pinned)
                VALUES ('image',?1,'Preview',1,'',1), ('image',?2,'Preview',2,'',0)",
            [active.to_str().unwrap(), deleted.to_str().unwrap()],
        ).unwrap();
        let removed = delete_history(&conn, &mut VecDeque::new(), None).unwrap().unwrap();
        assert_eq!(removed.pending.count, 1);
        conn.execute(
            "INSERT INTO favorites(content_type,content,html_content,sort_order,created_at,updated_at)
                VALUES ('rich_text','body',?,1,1,1)",
            [format!("<img src='file://{}'>", favorite.display())],
        ).unwrap();
        SqliteClipboardRepository::queue_attachment_deletions(&conn, std::slice::from_ref(&queued), 0).unwrap();
    }
    sweep_session_attachments(&repo, data, None, || Some(Vec::new())).unwrap();
    assert!(!unreferenced.exists());
    sweep_session_attachments(&repo, data, None, || panic!("all images still referenced")).unwrap();
    for file in [active, deleted, favorite, queued] {
        assert!(file.is_file(), "{}", file.display());
    }
    assert_eq!(conn.lock().unwrap().query_row(
        "SELECT count(*) FROM pending_attachment_deletions", [], |row| row.get::<_, i64>(0)
    ).unwrap(), 1);
}

#[test]
fn clipboard_files_and_uncertain_reads_wait_for_a_later_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let (_, repo) = database(data);
    let path = PathBuf::from(capture_session_image(data).content);
    let original = data.join("Photo with spaces.png");
    fs::copy(&path, &original).unwrap();
    let (named, _) = crate::database::copy_named_image(&original, path.parent().unwrap(), None).unwrap();
    let session = SessionHistory(RwLock::new(VecDeque::new()));
    sweep_session_attachments(&repo, data, None, || None).unwrap();
    assert!(named.exists() && path.exists());
    let invalid = original.join("child.png");
    assert_eq!(fs::metadata(&invalid).unwrap_err().kind(), std::io::ErrorKind::NotADirectory);
    sweep_session_attachments(&repo, data, Some(&session), || {
        Some(vec![invalid.to_str().unwrap().to_owned()])
    }).unwrap();
    assert!(named.exists() && path.exists());
    sweep_session_attachments(&repo, data, None, || {
        Some(vec![
            data.join("missing.png").to_str().unwrap().to_owned(),
            named.to_str().unwrap().to_owned(),
        ])
    }).unwrap();
    assert!(named.exists());
    assert!(!path.exists());
    let alias = data.join("alias.png");
    fs::hard_link(&named, &alias).unwrap();
    sweep_session_attachments(&repo, data, Some(&session), || Some(vec![alias.to_str().unwrap().to_owned()])).unwrap();
    assert!(named.exists());
    sweep_session_attachments(&repo, data, Some(&session), || Some(Vec::new())).unwrap();
    assert!(!named.exists());
    assert!(!named.parent().unwrap().exists());
    assert!(original.is_file() && alias.is_file());
}

#[test]
fn unowned_or_linked_directories_are_left_alone_without_reading_the_clipboard() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let (_, repo) = database(data);
    let foreign = data.join("session/attachments");
    fs::create_dir_all(&foreign).unwrap();
    let path = foreign.join("img_foreign.png");
    image::RgbImage::new(7, 4).save(&path).unwrap();
    prepare_session(data).unwrap();
    let own = session_storage_root(data).join("attachments");
    assert_ne!(own, foreign);
    let check = || sweep_session_attachments(&repo, data, None, || panic!("no owned image")).unwrap();
    check();
    symlink(&foreign, &own).unwrap();
    check();
    fs::remove_file(&own).unwrap();
    fs::create_dir(&own).unwrap();
    symlink(&foreign, own.join("img_0123456789abcdef")).unwrap();
    symlink(&path, own.join("img_link.png")).unwrap();
    check();
    assert!(path.exists());
    assert!(own.join("img_link.png").is_symlink());
}

#[test]
fn exit_stops_waiting_for_an_unfinished_attachment_write() {
    let dir = tempfile::tempdir().unwrap();
    let writers = RwLock::new(());
    let writing = writers.read().unwrap();
    let start = Instant::now();
    let timeout = Duration::from_millis(30);
    assert!(wait_for_attachment_writers(&writers, dir.path(), timeout).is_none());
    assert!(start.elapsed() < Duration::from_secs(1));
    drop(writing);
    let mut pending = PendingAttachments::default();
    pending.protect(dir.path());
    assert!(wait_for_attachment_writers(&writers, dir.path(), timeout).is_none());
    drop(pending);
    assert!(wait_for_attachment_writers(&writers, dir.path(), timeout).is_some());
}

#[test]
fn exit_skips_cleanup_when_the_attachment_lock_is_poisoned() {
    let dir = tempfile::tempdir().unwrap();
    let writers = RwLock::new(());
    let result = std::panic::catch_unwind(|| {
        let _guard = writers.write().unwrap();
        panic!("poison the attachment lock");
    });
    assert!(result.is_err());
    assert!(writers.is_poisoned());
    assert!(wait_for_attachment_writers(&writers, dir.path(), Duration::from_secs(1)).is_none());
}
