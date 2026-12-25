use super::*;

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .join(format!("dewclip-directory-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn default_path(&self) -> PathBuf {
        self.0.join("io.github.rexkev214.dewclip")
    }
    fn custom_path(&self) -> PathBuf {
        self.0.join("custom")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn requested_move_snapshots_latest_wal_and_rewrites_owned_paths() {
    let folder = Folder::new();
    let source = folder.default_path();
    let target = folder.custom_path();
    let config = folder.0.join("config");
    for path in [&source, &target, &config] {
        std::fs::create_dir(path).unwrap();
    }
    let conn = Connection::open(source.join("clipboard.db")).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;").unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    request_move(&config, &source, &target).unwrap();
    let attachments = source.join("attachments");
    std::fs::create_dir(&attachments).unwrap();
    let image = attachments.join("img_1.png");
    std::fs::write(&image, b"attachment").unwrap();
    let favorite_path = "saved/image.png";
    let favorite_file = source.join("favorites").join(favorite_path);
    std::fs::create_dir_all(favorite_file.parent().unwrap()).unwrap();
    std::fs::write(&favorite_file, b"favorite attachment").unwrap();
    let background = source.join("background.png");
    std::fs::write(&background, b"background").unwrap();
    let master_key = [42u8; 32];
    std::fs::write(source.join("master.key"), master_key).unwrap();
    let image_path = image.to_str().unwrap();
    let html = |path: &Path| format!("<img src=\"file://{}\">", path.display());
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, html_content, source_app, timestamp, preview, is_external)
             VALUES ('image', ?1, ?2, 'Preview', 1, 'Image', 1),
                    ('text', ?1, NULL, 'Notes', 2, 'Path as text', 0)",
        rusqlite::params![image_path, html(&image)],
    ).unwrap();
    conn.execute(
        "INSERT INTO favorites (content_type, content, preview, source_app, sort_order, created_at, updated_at)
             VALUES ('image', ?1, 'Saved image', 'Preview', 1, 1, 1)",
        [favorite_path],
    ).unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('app.custom_background', ?1)",
        [background.to_str().unwrap()],
    ).unwrap();
    conn.execute("INSERT INTO pending_attachment_deletions VALUES (?1, 120000)", [image_path]).unwrap();
    assert!(!config.join("datapath.txt").exists());
    let moved = apply_requested_move(&config, &source).unwrap().unwrap();
    assert_eq!(moved, target.canonicalize().unwrap());
    assert_eq!(redirected_directory(&config).unwrap(), moved);
    let new_db = Connection::open_with_flags(
        moved.join("clipboard.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    ).unwrap();
    let expected_path = moved.join("attachments/img_1.png");
    let read_text = |query| new_db.query_row(query, [], |row| row.get::<_, String>(0)).unwrap();
    assert_eq!(
        read_text("SELECT content FROM clipboard_history WHERE content_type = 'image'"),
        expected_path.to_str().unwrap()
    );
    assert_eq!(
        read_text("SELECT html_content FROM clipboard_history WHERE content_type = 'image'"),
        html(&expected_path)
    );
    assert_eq!(
        read_text("SELECT content FROM clipboard_history WHERE content_type = 'text'"),
        image_path
    );
    assert_eq!(
        read_text("SELECT path FROM pending_attachment_deletions"),
        expected_path.to_str().unwrap()
    );
    assert_eq!(read_text("SELECT content FROM favorites"), favorite_path);
    assert_eq!(
        std::fs::read(moved.join("favorites").join(favorite_path)).unwrap(),
        b"favorite attachment"
    );
    let moved_background = moved.join("background.png");
    assert_eq!(
        read_text("SELECT value FROM settings WHERE key = 'app.custom_background'"),
        moved_background.to_str().unwrap()
    );
    assert_eq!(std::fs::read(moved_background).unwrap(), b"background");
    assert_eq!(std::fs::read(moved.join("master.key")).unwrap(), master_key);
    assert_eq!(std::fs::read(expected_path).unwrap(), b"attachment");
    assert_eq!(std::fs::read(image).unwrap(), b"attachment");
    assert_eq!(conn.query_row("SELECT count(*) FROM clipboard_history", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
}

#[test]
fn undo_after_a_directory_move_restores_the_new_image_and_rich_text_paths() {
    use crate::infrastructure::repository::clipboard_repo::{
        deletion::{delete_history, undo_deletion}, SqliteClipboardRepository,
    };
    use std::sync::{Arc, Mutex};
    let folder = Folder::new();
    let source = folder.default_path();
    let target = folder.custom_path();
    let config = folder.0.join("config");
    for path in [&source, &target, &config] {
        std::fs::create_dir(path).unwrap();
    }
    let path = source.join("attachments/img_1.png");
    std::fs::create_dir(source.join("attachments")).unwrap();
    std::fs::write(&path, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    let writer = crate::database::init_db(source.join("clipboard.db").to_str().unwrap()).unwrap();
    let html = |path: &Path| format!("<img src=\"file://{}\">", path.display());
    writer.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview,is_external)
         VALUES('image',?1,?2,'Preview',1,'Image',1)",
        rusqlite::params![path.to_str().unwrap(), html(&path)],
    ).unwrap();
    let mut session = Default::default();
    let deletion = delete_history(&writer, &mut session, None).unwrap().unwrap();
    drop(writer);
    request_move(&config, &source, &target).unwrap();
    let moved = apply_requested_move(&config, &source).unwrap().unwrap();
    let conn = crate::database::init_db(moved.join("clipboard.db").to_str().unwrap()).unwrap();
    let writer = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(writer.clone());
    let conn = writer.lock().unwrap();
    undo_deletion(&repo, &conn, &mut session, Some(deletion.pending.undo_id)).unwrap();
    let restored = repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap();
    let expected = moved.join("attachments/img_1.png");
    assert_eq!(restored.content, expected.to_str().unwrap());
    assert_eq!(restored.html_content, Some(html(&expected)));
    assert_eq!(std::fs::read(expected).unwrap(), std::fs::read(path).unwrap());
}

#[test]
fn requested_move_rejects_a_corrupt_source_without_creating_an_empty_database() {
    let folder = Folder::new();
    let source = startup_directory(&folder.default_path()).unwrap();
    let target = folder.custom_path();
    std::fs::create_dir(&target).unwrap();
    let source_db = source.join("clipboard.db");
    drop(crate::database::init_db(source_db.to_str().unwrap()).unwrap());
    let mut corrupt = std::fs::read(&source_db).unwrap();
    corrupt[0] = 0;
    std::fs::write(&source_db, &corrupt).unwrap();

    request_move(&source, &source, &target).unwrap();
    assert!(apply_requested_move(&source, &source).is_err());
    assert!(!source.join("datapath.txt").exists());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    assert_eq!(std::fs::read(source_db).unwrap(), corrupt);
}

#[test]
fn requested_move_refuses_existing_db_and_rolls_back_on_unreadable_paths() {
    let folder = Folder::new();
    let source = folder.default_path();
    let target = folder.custom_path();
    let config = folder.0.join("config");
    for path in [&source, &target, &config] {
        std::fs::create_dir(path).unwrap();
    }
    let target_db = target.join("clipboard.db");
    std::fs::write(&target_db, b"owned by something else").unwrap();
    assert!(request_move(&config, &source, &target).is_err());
    assert_eq!(std::fs::read(&target_db).unwrap(), b"owned by something else");
    std::fs::remove_file(target_db).unwrap();
    let conn = Connection::open(source.join("clipboard.db")).unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, preview, is_external)
             VALUES ('image', 'dpapi:unreadable', 'Preview', 1, 'Image', 1);",
    ).unwrap();
    request_move(&config, &source, &target).unwrap();
    assert!(apply_requested_move(&config, &source).is_err());
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    assert!(!config.join("datapath.txt").exists());
    assert_eq!(conn.query_row("SELECT content FROM clipboard_history", [], |row| row.get::<_, String>(0)).unwrap(), "dpapi:unreadable");
}

#[test]
fn starts_with_an_unmarked_default_database_and_can_move_it_from_settings() {
    let folder = Folder::new();
    let default = folder.default_path();
    let target = folder.custom_path();
    let attachments = default.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    std::fs::create_dir(&target).unwrap();
    let image = attachments.join("existing.png");
    std::fs::write(&image, b"existing attachment").unwrap();
    let path = default.join("clipboard.db");
    let writer = crate::database::init_db(path.to_str().unwrap()).unwrap();
    writer.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;").unwrap();
    writer.execute(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, preview, is_external)
             VALUES ('image', ?1, 'Preview', 1, 'Existing image', 1)",
        [image.to_str().unwrap()],
    ).unwrap();
    assert!(default.join("clipboard.db-wal").is_file());
    assert!(!default.join(OWNER).exists());

    let active = startup_directory(&default).unwrap();
    assert_eq!(active, default);
    let db = crate::database::init_db(active.join("clipboard.db").to_str().unwrap()).unwrap();
    let saved_image = |conn: &Connection| {
        conn.query_row("SELECT content FROM clipboard_history", [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(saved_image(&db), image.to_str().unwrap());
    assert_eq!(std::fs::read(&image).unwrap(), b"existing attachment");
    assert!(!default.join(OWNER).exists());
    drop(db);
    drop(writer);

    request_move(&default, &active, &target).unwrap();
    let moved = apply_requested_move(&default, &active).unwrap().unwrap();
    assert_eq!(startup_directory(&default).unwrap(), moved);
    let db = crate::database::init_db(moved.join("clipboard.db").to_str().unwrap()).unwrap();
    let moved_image = moved.join("attachments/existing.png");
    assert_eq!(saved_image(&db), moved_image.to_str().unwrap());
    assert_eq!(std::fs::read(&moved_image).unwrap(), b"existing attachment");
    assert!(default.join("clipboard.db").is_file());
    assert_eq!(std::fs::read(image).unwrap(), b"existing attachment");
}

#[test]
fn finder_metadata_can_remain_in_a_move_target_without_accepting_user_files() {
    let folder = Folder::new();
    let source = folder.default_path();
    let target = folder.custom_path();
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&target).unwrap();
    drop(crate::database::init_db(source.join("clipboard.db").to_str().unwrap()).unwrap());
    std::fs::write(target.join(".DS_Store"), b"finder").unwrap();
    std::fs::write(target.join(".user-data"), b"keep").unwrap();
    assert!(request_move(&source, &source, &target).is_err());
    std::fs::remove_file(target.join(".user-data")).unwrap();
    request_move(&source, &source, &target).unwrap();
    apply_requested_move(&source, &source).unwrap();
    assert_eq!(std::fs::read(target.join(".DS_Store")).unwrap(), b"finder");
    assert!(target.join("clipboard.db").is_file());
}

#[test]
fn unavailable_saved_directory_is_rejected() {
    let folder = Folder::new();
    let default = folder.default_path();
    std::fs::create_dir(&default).unwrap();
    std::fs::write(default.join("datapath.txt"), folder.custom_path().to_str().unwrap()).unwrap();
    let error = startup_directory(&default).unwrap_err();
    assert_eq!(error, "data_directory_unavailable");
    assert!(localized_directory_error(&error, false).contains("unavailable"));
    assert!(localized_directory_error(&error, true).contains("不可用"));
    assert!(!default.join("clipboard.db").exists());
}

#[test]
fn session_startup_preserves_an_unmarked_directory() {
    let folder = Folder::new();
    let original = folder.0.join("session");
    std::fs::create_dir(&original).unwrap();
    std::fs::write(original.join("user-file"), b"keep").unwrap();
    prepare_session(&folder.0).unwrap();
    let session = session_storage_root(&folder.0);
    assert_ne!(session, original);
    assert!(owns_session(&session));
    prepare_session(&folder.0).unwrap();
    assert_eq!(session_storage_root(&folder.0), session);
    assert_eq!(std::fs::read(original.join("user-file")).unwrap(), b"keep");
}

#[test]
fn a_move_to_a_quoted_path_keeps_rich_images_readable() {
    let folder = Folder::new();
    let source = folder.default_path();
    let target = folder.0.join("John's SSD");
    std::fs::create_dir_all(source.join("attachments")).unwrap();
    std::fs::create_dir(&target).unwrap();
    let image = source.join("attachments/x.png");
    std::fs::write(&image, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    let conn = crate::database::init_db(source.join("clipboard.db").to_str().unwrap()).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Safari',1,'')",
        [format!("<img src='file://{}'>", image.display())],
    ).unwrap();
    drop(conn);
    request_move(&source, &source, &target).unwrap();
    let moved = apply_requested_move(&source, &source).unwrap().unwrap();
    std::fs::remove_file(image).unwrap();
    let db = crate::database::open_read_only(&moved.join("clipboard.db")).unwrap();
    let html: String = db.query_row("SELECT html_content FROM clipboard_history", [], |r| r.get(0)).unwrap();
    assert!(html.contains("John%27s SSD/attachments/x.png"));
    assert!(crate::services::clipboard::embed_local_images(&html).contains("data:image/png;"));
}

#[test]
fn rewrites_encoded_paths_without_rewriting_neighbor_directories() {
    let old = Path::new("/Users/A B/io.github.rexkev214.dewclip");
    let new = Path::new("/Users/A B/custom");
    assert_eq!(
        rewrite_text(
            "file:///Users/A%20B/io.github.rexkev214.dewclip/attachments/a.png",
            old,
            new,
            directory_end,
        ),
        "file:///Users/A B/custom/attachments/a.png"
    );
    assert_eq!(
        rewrite_text("/Users/A B/io.github.rexkev214.dewclip-other/a", old, new, directory_end),
        "/Users/A B/io.github.rexkev214.dewclip-other/a"
    );
    let source = Path::new("/a/data");
    let target = Path::new("/b/新 目录");
    for url in ["file:///a/data-other/x", "file:///a/d%61ta-other/x", "file:///else/a/data/x"] {
        assert_eq!(rewrite_text(url, source, target, directory_end), url);
    }
    assert_eq!(
        rewrite_text("file://%2Fa%2F%64%61%74%61%2Fx", source, target, directory_end),
        "file:///b/新 目录%2Fx",
    );
}
#[cfg(not(feature = "portable"))]
#[test]
fn requested_move_rewrites_encrypted_media_paths() {
    use crate::infrastructure::encryption;
    let f = Folder::new();
    let old = f.default_path();
    let new = f.custom_path();
    std::fs::create_dir_all(old.join("attachments")).unwrap();
    std::fs::create_dir(&new).unwrap();
    std::fs::write(old.join("attachments/secret.png"), b"attachment").unwrap();
    let conn = Connection::open(old.join("clipboard.db")).unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    let encrypted =
        encryption::encrypt_for_storage(&old.join("attachments/secret.png").to_string_lossy()).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, preview, is_external)
             VALUES ('image', ?1, 'Preview', 1, 'Image', 1)",
        [encrypted],
    )
    .unwrap();
    drop(conn);
    request_move(&old, &old, &new).unwrap();
    let moved = apply_requested_move(&old, &old).unwrap().unwrap();
    let conn = Connection::open(new.join("clipboard.db")).unwrap();
    let value: String = conn
        .query_row("SELECT content FROM clipboard_history", [], |r| r.get(0))
        .unwrap();
    assert!(value.starts_with("enc1:"));
    assert_eq!(
        encryption::decrypt_stored_value(&value).unwrap(),
        moved.join("attachments/secret.png").to_string_lossy()
    );
}
