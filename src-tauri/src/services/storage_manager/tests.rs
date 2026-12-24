use super::*;
use rusqlite::params;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::Arc;

#[test]
fn list_reads_see_committed_changes_while_the_writer_is_busy() {
    tauri::async_runtime::block_on(check_concurrent_list_reads());
}

async fn check_concurrent_list_reads() {
    use crate::infrastructure::repository::{clipboard_repo::{ClipboardRepository, ClipboardSortMode}, favorites_repo};
    let dir = TestDirectory::new();
    let writer = dir.database();
    let repo = Arc::new(SqliteClipboardRepository::with_reader(writer.clone(), &dir.0.join("clipboard.db")).unwrap());
    writer.lock().unwrap().execute_batch("INSERT INTO clipboard_history(id,content_type,content,source_app,preview,timestamp)
        VALUES(1,'text','before','Notes','before',1);
        INSERT INTO favorites(id,content_type,content,created_at,updated_at,sort_order) VALUES(1,'text','before',1,1,1)").unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (finish, resume) = std::sync::mpsc::channel();
    let background = tokio::task::spawn_blocking(move || {
        let mut conn = writer.lock().unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE clipboard_history SET content='after' WHERE id=1", []).unwrap();
        tx.execute("UPDATE favorites SET content='after' WHERE id=1", []).unwrap();
        entered.send(()).unwrap();
        resume.recv().unwrap();
        tx.commit().unwrap();
    });
    started.await.unwrap();
    let fetch = |repo: Arc<SqliteClipboardRepository>| tokio::task::spawn_blocking(move || {
        let page = repo.history_with_session(vec![], 80, 0, None, ClipboardSortMode::Manual).unwrap();
        let entry = repo.get_entry_by_id(1).unwrap().unwrap();
        let conn = repo.reader.lock().unwrap();
        let favorites = favorites_repo::list(&conn).unwrap();
        assert_eq!(conn.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0)).unwrap(), 5000);
        assert!(conn.execute("DELETE FROM favorites", []).is_err());
        assert_eq!(conn.query_row("SELECT count(*) FROM sqlite_temp_schema WHERE name='history_trigrams'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        [page[0].content.clone(), entry.content, favorites[0].content.clone()]
    });
    let during = tokio::time::timeout(std::time::Duration::from_secs(2), fetch(repo.clone())).await;
    finish.send(()).unwrap();
    background.await.unwrap();
    assert_eq!(during.unwrap().unwrap(), ["before", "before", "before"]);
    assert_eq!(fetch(repo.clone()).await.unwrap(), ["after", "after", "after"]);
    assert_eq!(repo.search_filtered("after", 1, false, false, None).unwrap()[0].id, 1);
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("dewclip-storage-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn database(&self) -> Arc<Mutex<Connection>> {
        let path = self.0.join("clipboard.db");
        Arc::new(Mutex::new(
            crate::database::init_db(path.to_str().unwrap()).unwrap(),
        ))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
#[ignore = "measures overlapping list reads and background writes on 50,000 rows"]
fn list_connection_wait_under_background_work() {
    use crate::app::history_fixture::{seed_history, HISTORY_ROWS};
    use crate::domain::models::EntryVersion;
    use crate::infrastructure::repository::{clipboard_repo::ClipboardSortMode, favorites_repo, history_search_index};
    use std::sync::Barrier;
    use std::time::{Duration, Instant, SystemTime};

    let dir = TestDirectory::new();
    let writer = dir.database();
    let repo = SqliteClipboardRepository::with_reader(writer.clone(), &dir.0.join("clipboard.db")).unwrap();
    let reader = &repo.reader;
    {
        let mut conn = writer.lock().unwrap();
        seed_history(&mut conn, &dir.0, HISTORY_ROWS, 1_700_000_000_000).unwrap();
        conn.execute_batch("INSERT INTO favorites(content_type,content,sort_order,created_at,updated_at)
            SELECT 'text',preview,id,1,1 FROM clipboard_history LIMIT 100").unwrap();
    }
    let mut capture = repo.get_entry_by_id_with_conn(&writer.lock().unwrap(), 1).unwrap().unwrap();
    capture.id = 0;
    capture.content_type = "text".into();
    let version = {
        let conn = writer.lock().unwrap();
        let id = conn.query_row("SELECT max(id) FROM clipboard_history WHERE content_type='image'", [], |r| r.get(0)).unwrap();
        EntryVersion::from_entry(&repo.get_entry_by_id_with_conn(&conn, id).unwrap().unwrap())
    };
    let barrier = Barrier::new(3);
    for activity in ["index", "ocr", "capture", "sweep", "daily", "retention"] {
        std::thread::scope(|scope| {
            for list in ["history", "favorites"] {
                let (barrier, repo) = (&barrier, &repo);
                scope.spawn(move || {
                    let mut waits = Vec::new();
                    for i in 0..24 {
                        barrier.wait();
                        let start = Instant::now();
                        let conn = reader.lock().unwrap();
                        waits.push(start.elapsed().as_secs_f64() * 1000.);
                        if list == "history" {
                            repo.history_with_session_from(&conn, Vec::new(), 80, i*80, None, ClipboardSortMode::Manual).unwrap();
                        } else {
                            assert_eq!(favorites_repo::list(&conn).unwrap().len(), 100);
                        }
                        drop(conn);
                        barrier.wait();
                    }
                    waits.sort_by(f64::total_cmp);
                    eprintln!("wait {activity} {list} P50={:.3} P95={:.3} max={:.3} ms", waits[11], waits[22], waits[23]);
                });
            }
            for i in 0..24 {
                let conn = writer.lock().unwrap();
                let file = dir.0.join("attachments").join(format!("unused-{i}.png"));
                if matches!(activity, "daily" | "sweep") {
                    let handle = fs::File::create(&file).unwrap();
                    handle.set_modified(SystemTime::now() - Duration::from_secs(90_000)).unwrap();
                    if activity == "sweep" {
                        conn.execute("INSERT INTO pending_attachment_deletions(path,delete_after) VALUES(?,0)", [file.to_str()]).unwrap();
                    }
                }
                barrier.wait();
                match activity {
                    "retention" => { apply_batch(CleanupRule::Age(i64::MAX), &repo, &conn, &dir.0, std::iter::empty(), &mut HashSet::new()).unwrap(); }
                    "daily" | "sweep" => {
                        let files = if activity == "daily" { repo.disk_reconciliation_candidates(&conn, &dir.0).unwrap() } else { Vec::new() };
                        repo.sweep_attachment_deletions(&conn, &dir.0, files, std::iter::empty()).unwrap();
                    }
                    "index" => { history_search_index::fill_batch(&conn).unwrap(); }
                    "ocr" => { assert!(repo.store_ocr_for_version(&conn, &version, &format!("image text {i}")).unwrap()); }
                    "capture" => {
                        capture.content = format!("captured text {i}");
                        repo.save_with_conn(&conn, &capture, Some(&dir.0), None).unwrap();
                    }
                    _ => unreachable!(),
                }
                drop(conn);
                barrier.wait();
            }
        });
    }
}

#[test]
fn retention_checks_all_activity_times_and_protects_pins_tags_and_favorites() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history
                (id, content_type, content, source_app, timestamp, preview, created_at, last_used_at, sort_at, is_pinned, tags)
             VALUES
                (1, 'text', 'expired', 'Notes', 1, 'expired', 1, 1, 1, 0, '[]'),
                (2, 'text', 'recent', 'Notes', 2, 'recent', 100, 2, 2, 0, '[]'),
                (3, 'text', 'used', 'Notes', 3, 'used', 3, 100, 3, 0, '[]'),
                (4, 'text', 'sorted', 'Notes', 4, 'sorted', 4, 4, 100, 0, '[]'),
                (5, 'text', 'pinned', 'Notes', 5, 'pinned', 5, 5, 5, 1, '[]'),
                (6, 'text', 'old tag', 'Notes', 6, 'old tag', 6, 6, 6, 0, '[\"label\"]'),
                (7, 'text', 'tag', 'Notes', 7, 'tag', 7, 7, 7, 0, '[]');
             INSERT INTO entry_tags (entry_id, tag) VALUES (7, 'label');
             INSERT INTO favorites (content_type, content, sort_order, created_at, updated_at)
             VALUES ('text', 'favorite copy', 1, 1, 1);",
    ).unwrap();
    let mut deleted = HashSet::new();
    assert!(!apply_batch(
        CleanupRule::Age(100),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert_eq!(
        deleted,
        HashSet::from([EntryIdentity {
            id: 1,
            created_at: 1
        }])
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM clipboard_history", [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        6
    );
    assert_eq!(
        conn.query_row("SELECT content FROM favorites", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "favorite copy"
    );
    assert_eq!(path_bytes(&dir.0.join("clipboard.db-wal")).unwrap(), 0);
}

#[test]
fn size_cleanup_waits_for_every_batch_of_expired_deletions() {
    use crate::infrastructure::repository::clipboard_repo::deletion::delete_history;
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    let protected = || repo.protected_history_bytes(&conn, &dir.0.join("attachments"), u64::MAX).unwrap();
    let fixed = protected();
    conn.execute_batch(
        "WITH RECURSIVE ids(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM ids WHERE id<501)
         INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,created_at,sort_at)
         SELECT 'text',printf('%2000d',id),'Notes',id,'stored',id,id FROM ids;",
    ).unwrap();
    crate::infrastructure::repository::migrations::migrate_storage(&conn).unwrap();
    let pending = delete_history(&conn, &mut Default::default(), None).unwrap().unwrap().pending;
    conn.execute("INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,created_at,sort_at)
        VALUES ('text',printf('%2000000d',1),'Notes',1000,'current',1000,1000)", []).unwrap();
    crate::infrastructure::repository::migrations::migrate_storage(&conn).unwrap();
    let copy_count = || conn.query_row("SELECT count(*) FROM history_copies", [], |row| row.get::<_,usize>(0)).unwrap();
    assert_eq!(copy_count(), 502);
    assert_eq!(protected(), fixed);
    let run = || {
        let mut deleted = HashSet::new();
        apply_batch(CleanupRule::Size(BYTES_PER_MB), &repo, &conn, &dir.0, std::iter::empty(), &mut deleted).unwrap();
        deleted.len()
    };
    assert_eq!(run(), 0);
    conn.execute("UPDATE deleted_history SET expires_at=0", []).unwrap();
    assert_eq!(run(), 0);
    assert_eq!(expire_deletions(&conn, &dir.0, pending.expires_at).unwrap(), 500);
    assert_eq!(copy_count(), 2);
    assert_eq!(run(), 0);
    assert_eq!(expire_deletions(&conn, &dir.0, pending.expires_at).unwrap(), 1);
    assert_eq!(run(), 1);
    assert_eq!(copy_count(), 0);
}

#[test]
fn size_cleanup_removes_oldest_batch_and_sweeps_only_unreferenced_attachments() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    let attachments = dir.0.join("attachments");
    fs::create_dir(&attachments).unwrap();
    let shared = attachments.join("img_1.png");
    let unused = attachments.join("img_2.png");
    fs::File::create(&shared)
        .unwrap()
        .set_len(BYTES_PER_MB)
        .unwrap();
    fs::File::create(&unused)
        .unwrap()
        .set_len(2 * BYTES_PER_MB)
        .unwrap();
    let shared_html = format!("<img src=\"file://{}\">", shared.display());
    let unused_html = format!("<img src=\"file://{}\">", unused.display());
    conn.execute(
        "INSERT INTO clipboard_history
                (id, content_type, content, html_content, source_app, timestamp, preview, created_at, sort_at)
             VALUES (1, 'rich_text', 'body', ?1, 'Notes', 1, 'body', 1, 1)",
        [format!("{shared_html}{unused_html}")],
    ).unwrap();
    for id in 2..=51 {
        conn.execute(
            "INSERT INTO clipboard_history
                    (id, content_type, content, source_app, timestamp, preview, created_at, sort_at)
                 VALUES (?1, 'text', 'copied text', 'Notes', ?1, 'text', ?1, ?1)",
            [id],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO favorites (content_type, content, html_content, sort_order, created_at, updated_at)
             VALUES ('rich_text', 'favorite copy', ?1, 1, 1, 1)",
        [shared_html],
    ).unwrap();
    let rule = CleanupRule::Size(2 * BYTES_PER_MB);
    let mut deleted = HashSet::new();
    assert!(
        !apply_batch(rule, &repo, &conn, &dir.0, std::iter::empty(), &mut deleted).unwrap()
    );
    assert!(
        !apply_batch(rule, &repo, &conn, &dir.0, std::iter::empty(), &mut deleted).unwrap()
    );
    assert_eq!(deleted.len(), 50);
    assert_eq!(
        conn.query_row("SELECT id FROM clipboard_history", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        51
    );
    assert!(!unused.exists());
    assert!(shared.exists());
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM pending_attachment_deletions",
            [],
            |row| row.get::<_, u64>(0)
        )
        .unwrap(),
        0
    );
    conn.execute("UPDATE clipboard_history SET is_pinned = 1", [])
        .unwrap();
    deleted.clear();
    assert!(!apply_batch(
        CleanupRule::Size(1),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert!(deleted.is_empty());
}

#[test]
fn size_cleanup_reclaims_wal_and_excludes_favorites_and_thumbnail_cache() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    fs::create_dir(dir.0.join("favorites")).unwrap();
    fs::create_dir(dir.0.join("thumbnails")).unwrap();
    for file in ["favorites/media.mp4", "thumbnails/cover.jpg"] {
        fs::File::create(dir.0.join(file))
            .unwrap()
            .set_len(4 * BYTES_PER_MB)
            .unwrap();
    }
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, preview)
             VALUES ('text', 'copied text', 'Notes', 1, 'text')",
        [],
    )
    .unwrap();
    let committed_bytes = path_bytes(&dir.0.join("clipboard.db")).unwrap()
        + path_bytes(&dir.0.join("clipboard.db-shm")).unwrap();
    assert!(database_bytes(&dir.0).unwrap() > committed_bytes);
    let mut deleted = HashSet::new();
    assert!(!apply_batch(
        CleanupRule::Size(BYTES_PER_MB),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert!(deleted.is_empty());
    let mut estimated =
        database_bytes(&dir.0).unwrap() - path_bytes(&dir.0.join("clipboard.db-wal")).unwrap();
    assert!(checkpoint(&conn).unwrap());
    estimated = estimated.max(database_bytes(&dir.0).unwrap());
    for revision in 0..4 {
        conn.execute(
            "UPDATE clipboard_history SET use_count = ?1",
            params![revision + 1],
        )
        .unwrap();
    }
    assert!(database_bytes(&dir.0).unwrap() > estimated);
    assert!(!apply_batch(
        CleanupRule::Size(estimated),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert!(deleted.is_empty());
    assert_eq!(path_bytes(&dir.0.join("clipboard.db-wal")).unwrap(), 0);
}

#[test]
fn size_cleanup_stops_at_the_limit_on_a_database_without_auto_vacuum() {
    let dir = TestDirectory::new();
    let old_db = Connection::open(dir.0.join("clipboard.db")).unwrap();
    old_db
        .execute_batch("PRAGMA auto_vacuum = NONE; CREATE TABLE old_database (value TEXT);")
        .unwrap();
    drop(old_db);

    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    assert_eq!(
        conn.query_row("PRAGMA auto_vacuum", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        0
    );
    conn.execute_batch(
        "WITH RECURSIVE entries(id) AS (VALUES(1) UNION ALL SELECT id + 1 FROM entries WHERE id < 125)
             INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, sort_at)
             SELECT id, 'text', CAST(zeroblob(32768) AS TEXT), 'Notes', id, 'copied text', id FROM entries;",
    ).unwrap();
    let max_bytes = 3 * BYTES_PER_MB;
    assert!(checkpoint(&conn).unwrap());
    let file_bytes = path_bytes(&dir.0.join("clipboard.db")).unwrap();
    assert!(database_used_bytes(&conn).unwrap() > max_bytes);

    let mut deleted = HashSet::new();
    while apply_batch(
        CleanupRule::Size(max_bytes),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted,
    )
    .unwrap()
    {}
    assert_eq!(deleted.len(), 50);
    assert_eq!(path_bytes(&dir.0.join("clipboard.db")).unwrap(), file_bytes);
    assert!(file_bytes > max_bytes);
    assert!(database_used_bytes(&conn).unwrap() <= max_bytes);
    assert_eq!(
        conn.query_row("SELECT count(*) FROM clipboard_history", [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        75
    );
    assert!(!apply_batch(
        CleanupRule::Size(max_bytes),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert_eq!(deleted.len(), 50);
}

#[test]
fn orphan_bytes_do_not_trigger_history_deletion() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    let attachments = dir.0.join("attachments");
    fs::create_dir(&attachments).unwrap();
    fs::File::create(attachments.join("unreferenced.bin"))
        .unwrap()
        .set_len(2 * BYTES_PER_MB)
        .unwrap();
    conn.execute_batch(
        "WITH RECURSIVE entries(id) AS (VALUES(1) UNION ALL SELECT id + 1 FROM entries WHERE id < 60)
             INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, sort_at)
             SELECT id, 'text', 'x', 'Notes', id, 'x', id FROM entries;",
    ).unwrap();
    let mut deleted = HashSet::new();
    assert!(!apply_batch(
        CleanupRule::Size(BYTES_PER_MB),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert!(deleted.is_empty());
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM clipboard_history", [], |row| row.get::<_, u64>(0)).unwrap(), 60);
}

#[test]
fn corrupt_content_preserves_the_verified_preview_reference() {
    let dir = TestDirectory::new();
    let db = dir.database();
    let repo = SqliteClipboardRepository::new(db.clone());
    let conn = db.lock().unwrap();
    let folder = dir.0.join("attachments");
    fs::create_dir(&folder).unwrap();
    let kept = folder.join("shared file.png");
    let unused = folder.join("unused.png");
    for path in [&kept, &unused] {
        fs::write(path, b"image").unwrap();
    }
    let preview = "file://shared%20file.png";
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, preview, content_hash, source_app, timestamp)
         VALUES ('text', ?1, ?1, ?2, 'Notes', 1)",
        params![preview, crate::database::calc_text_hash(preview) as i64],
    ).unwrap();
    repo.encrypt_entry_with_conn(&conn, 1).unwrap();
    conn.execute("UPDATE clipboard_history SET content = substr(content, 1, length(content) - 4)", []).unwrap();
    assert!(repo.get_entry_by_id_with_conn(&conn, 1).is_err());
    SqliteClipboardRepository::queue_attachment_deletions(&conn, &[kept.clone(), unused.clone()], 0).unwrap();
    repo.sweep_attachment_deletions(&conn, &dir.0, Vec::new(), std::iter::empty()).unwrap();
    assert!(kept.exists());
    assert!(!unused.exists());
}

#[test]
fn truncated_preview_keeps_uncertain_files_and_defers_the_next_scan() {
    let dir = TestDirectory::new();
    let db = dir.database();
    let repo = SqliteClipboardRepository::new(db.clone());
    let conn = db.lock().unwrap();
    let folder = dir.0.join("attachments");
    fs::create_dir(&folder).unwrap();
    let attachment = folder.join("after-preview.png");
    fs::write(&attachment, b"image").unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, preview, content_hash, source_app, timestamp)
         VALUES ('text', 'dpapi:unreadable', 'See ...', ?1, 'Notes', 1)",
        [crate::database::calc_text_hash(attachment.to_str().unwrap()) as i64],
    ).unwrap();
    SqliteClipboardRepository::queue_attachment_deletions(&conn, std::slice::from_ref(&attachment), 0).unwrap();
    repo.sweep_attachment_deletions(&conn, &dir.0, Vec::new(), std::iter::empty()).unwrap();
    assert!(attachment.exists());
    assert!(conn.query_row("SELECT delete_after FROM pending_attachment_deletions", [], |r| r.get::<_, i64>(0)).unwrap()
        > chrono::Utc::now().timestamp_millis() + 30_000);
}

#[test]
fn editing_an_image_queues_its_previous_image_and_html_in_the_same_transaction() {
    let dir = TestDirectory::new();
    let db = dir.database();
    let repo = SqliteClipboardRepository::new(db.clone());
    let conn = db.lock().unwrap();
    let folder = dir.0.join("attachments");
    fs::create_dir(&folder).unwrap();
    let old = folder.join("original.png");
    let inline = folder.join("inline.png");
    let new = folder.join("edited.png");
    for path in [&old, &inline, &new] {
        fs::write(path, b"image").unwrap();
    }
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, html_content, preview, timestamp, source_app)
         VALUES (1, 'image', ?1, ?2, '', 1, 'Preview')",
        params![old.to_str().unwrap(), format!("<img src=\"file://{}\">", inline.display())],
    ).unwrap();
    {
        let tx = conn.unchecked_transaction().unwrap();
        repo.update_entry_content_with_conn(&tx, 1, new.to_str().unwrap(), "", Some(&dir.0)).unwrap();
        assert_eq!(tx.query_row("SELECT COUNT(*) FROM pending_attachment_deletions", [], |r| r.get::<_, u64>(0)).unwrap(), 2);
    }
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM pending_attachment_deletions", [], |r| r.get::<_, u64>(0)).unwrap(), 0);
    repo.update_entry_content_with_conn(&conn, 1, new.to_str().unwrap(), "", Some(&dir.0)).unwrap();
    repo.sweep_attachment_deletions(&conn, &dir.0, Vec::new(), std::iter::empty()).unwrap();
    assert!(new.exists());
    assert!(!old.exists() && !inline.exists());
}

#[test]
fn an_over_limit_protected_history_pauses_pruning_and_sets_the_usage_note() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let repo = SqliteClipboardRepository::new(database.clone());
    let conn = database.lock().unwrap();
    let attachments = dir.0.join("attachments");
    fs::create_dir(&attachments).unwrap();
    let image = attachments.join("protected.png");
    fs::File::create(&image)
        .unwrap()
        .set_len(BYTES_PER_MB / 2)
        .unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, is_pinned)
             VALUES (1, 'text', CAST(zeroblob(655360) AS TEXT), 'Notes', 1, 'pinned', 1),
                    (2, 'text', 'ordinary', 'Notes', 2, 'ordinary', 0);",
    ).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, is_external)
             VALUES (3, 'image', ?1, 'Notes', 3, 'tagged image', 1)",
        [image.to_str().unwrap()],
    ).unwrap();
    conn.execute(
        "INSERT INTO entry_tags (entry_id, tag) VALUES (3, 'important')",
        [],
    )
    .unwrap();
    assert!(protected_over_limit(&repo, &conn, &dir.0, BYTES_PER_MB).unwrap());
    assert!(!protected_over_limit(&repo, &conn, &dir.0, 2 * BYTES_PER_MB).unwrap());
    let mut deleted = HashSet::new();
    assert!(!apply_batch(
        CleanupRule::Size(BYTES_PER_MB),
        &repo,
        &conn,
        &dir.0,
        std::iter::empty(),
        &mut deleted
    )
    .unwrap());
    assert!(deleted.is_empty());
    assert_eq!(
        conn.query_row("SELECT count(*) FROM clipboard_history", [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        3
    );
    assert!(image.exists());
}

#[test]
fn storage_totals_ignore_symlinks_and_clearing_only_removes_thumbnail_caches() {
    let dir = TestDirectory::new();
    let database = dir.database();
    let root = &dir.0;
    let cache = root.join("cache/thumbnails");
    // A directory created by the user can occupy the standard session name.
    fs::create_dir_all(root.join("session/thumbnails")).unwrap();
    fs::write(root.join("session/thumbnails/keep.jpg"), b"user file").unwrap();
    crate::app::data_directory::prepare_session(root).unwrap();
    let session_cache = session_storage_root(root).join("thumbnails");
    for (path, bytes) in [
        (root.join("attachments/photo.png"), 11),
        (root.join("favorites/media.mp4"), 17),
        (cache.join("cover.jpg"), 19),
        (session_cache.join("cover.jpg"), 23),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().set_len(bytes).unwrap();
    }
    symlink(root, root.join("attachments/loop")).unwrap();
    symlink(root.join("favorites/media.mp4"), cache.join("elsewhere")).unwrap();

    let db_bytes: u64 = ["clipboard.db", "clipboard.db-wal", "clipboard.db-shm"]
        .iter()
        .map(|file| fs::metadata(root.join(file)).unwrap().len())
        .sum();
    let usage = storage_usage(root, &cache).unwrap();
    assert_eq!(usage.database_bytes, db_bytes);
    assert_eq!(usage.history_attachments_bytes, 11);
    assert_eq!(usage.favorites_media_bytes, 17);
    assert_eq!(usage.thumbnail_cache_bytes, 42);
    assert_eq!(usage.total_bytes, db_bytes + 70);

    assert_eq!(clear_thumbnail_dirs(root, &cache).unwrap(), 42);
    assert_eq!(clear_thumbnail_dirs(root, &cache).unwrap(), 0);
    assert!(!cache.exists() && !session_cache.exists());
    assert!(root.join("attachments/photo.png").exists());
    assert!(root.join("favorites/media.mp4").exists());
    assert!(root.join("session/thumbnails/keep.jpg").exists());
    assert_eq!(
        storage_usage(root, &cache).unwrap().thumbnail_cache_bytes,
        0
    );
    drop(database);
}

#[test]
fn reconciliation_and_storage_limit_count_only_referenced_image_backups() {
    let dir = TestDirectory::new();
    let db = dir.database();
    let repo = SqliteClipboardRepository::new(db.clone());
    let conn = db.lock().unwrap();
    let folder = dir.0.join("attachments");
    let kept = folder.join("img_0123456789abcdef/photo.png");
    let orphan = folder.join("img_fedcba9876543210/photo.png");
    let fresh = folder.join("img_0123456789abcdef/new.png");
    let deep = folder.join("img_0123456789abcdef/deeper/photo.png");
    let unmanaged = folder.join("img_wrong/photo.png");
    let outside = dir.0.join("elsewhere/photo.png");
    for path in [&kept, &orphan, &deep, &unmanaged, &outside] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"backup").unwrap();
        fs::File::open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(2 * 86400)).unwrap();
    }
    fs::write(&fresh, b"new").unwrap();
    symlink(outside.parent().unwrap(), folder.join("img_1111111111111111")).unwrap();
    let link = kept.with_file_name("link.png");
    symlink(&outside, &link).unwrap();
    conn.execute("INSERT INTO clipboard_history (content_type, content, preview, timestamp, source_app, is_pinned)
        VALUES ('image', ?1, '', 1, 'Finder', 1)", [kept.to_str().unwrap()]).unwrap();

    let candidates = repo.disk_reconciliation_candidates(&conn, &dir.0).unwrap();
    assert_eq!(candidates.iter().collect::<std::collections::HashSet<_>>(),
               std::collections::HashSet::from([&kept, &orphan]));
    assert_eq!(history_used_bytes(&repo, &conn, &dir.0).unwrap(), database_used_bytes(&conn).unwrap() + 6);
    let protected = repo.protected_history_bytes(&conn, &folder, u64::MAX).unwrap();
    repo.sweep_attachment_deletions(&conn, &dir.0, candidates, std::iter::empty()).unwrap();
    assert!(!orphan.parent().unwrap().exists());
    for path in [&kept, &fresh, &deep, &unmanaged, &outside, &link] {
        assert!(path.exists(), "{}", path.display());
    }
    fs::write(&kept, b"").unwrap();
    assert_eq!(repo.protected_history_bytes(&conn, &folder, u64::MAX).unwrap() + 6, protected);
}

#[test]
fn disk_reconciliation_respects_new_files_writers_and_deferred_deletions() {
    let dir = TestDirectory::new();
    let db = dir.database();
    let repo = SqliteClipboardRepository::new(db.clone());
    let conn = db.lock().unwrap();
    let folder = dir.0.join("attachments");
    fs::create_dir(&folder).unwrap();
    let old = folder.join("orphan.png");
    let fresh = folder.join("fresh.png");
    let pending = folder.join("writing.png");
    let pasted = folder.join("pasted.png");
    let referenced = folder.join("referenced.png");
    for path in [&old, &pending, &pasted, &referenced] {
        fs::File::create(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(2 * 86400)).unwrap();
    }
    fs::write(&fresh, b"fresh").unwrap();
    let mut writer = crate::database::PendingAttachments::default();
    writer.protect(&pending);
    SqliteClipboardRepository::queue_attachment_deletions(&conn, std::slice::from_ref(&pasted), i64::MAX).unwrap();
    conn.execute("INSERT INTO clipboard_history (content_type, content, preview, timestamp, source_app)
        VALUES ('image', ?1, '', 1, '')", [referenced.to_str().unwrap()]).unwrap();
    let candidates = repo.disk_reconciliation_candidates(&conn, &dir.0).unwrap();
    repo.sweep_attachment_deletions(&conn, &dir.0, candidates, std::iter::empty()).unwrap();
    assert!(!old.exists());
    for path in [fresh, pending, pasted, referenced] {
        assert!(path.exists(), "{}", path.display());
    }
}
