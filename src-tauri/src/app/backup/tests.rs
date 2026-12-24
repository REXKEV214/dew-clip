use super::*;
use rusqlite::Connection;
use std::io::Write;
use zip::write::SimpleFileOptions;

fn directory(parent: &Path, name: &str) -> PathBuf {
    let root = parent.join(name);
    fs::create_dir(&root).unwrap();
    root
}

fn seed(root: &Path) -> Connection {
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    for name in [
        "attachments/img_1234567890abcdef",
        "attachments/notes/empty",
        "favorites/documents/extra",
    ] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    let image = root.join("attachments/img_1234567890abcdef/截图.png");
    fs::write(
        root.join("attachments/notes/kept.txt"),
        b"unreferenced attachment",
    )
    .unwrap();
    fs::write(
        root.join("favorites/documents/extra/kept.txt"),
        b"unreferenced favorite file",
    )
    .unwrap();
    fs::write(&image, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    fs::write(root.join("attachments/private.txt"), b"private attachment").unwrap();
    fs::hard_link(
        root.join("attachments/private.txt"),
        root.join("attachments/notes/private-alias"),
    )
    .unwrap();
    fs::write(root.join("favorites/documents/file.txt"), b"favorite").unwrap();
    fs::write(root.join("favorites/extra"), b"private favorite media").unwrap();
    conn.execute("INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,is_external)
        VALUES ('image',?,'Finder',11,'Image',1)", [image.to_str().unwrap()]).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,tags)
        VALUES ('file',?,'Notes',12,'private preview','[\"密码\"]')",
        [
            crate::infrastructure::encryption::encrypt_for_storage(&format!(
                "{}\n{}",
                root.join("attachments/private.txt").display(),
                image.display()
            ))
            .unwrap(),
        ],
    )
    .unwrap();
    conn.execute_batch("INSERT INTO favorites(content_type,content,sort_order,created_at,updated_at)
        VALUES ('file','documents/file.txt',1,1,1);
        INSERT INTO favorite_meta VALUES(1,1,'Title','[\"work\"]',1);
        INSERT INTO settings(key,value) VALUES('app.translate_openai_key','private-key'),('app.update_etag','old-machine');
        UPDATE settings SET value='Alt+Z' WHERE key='app.hotkey';").unwrap();
    conn.execute(
        "INSERT INTO favorites(content_type,content,is_encrypted,sort_order,created_at,updated_at)
        VALUES ('file',?,1,2,2,2)",
        [crate::infrastructure::encryption::encrypt_for_storage("extra").unwrap()],
    )
    .unwrap();
    conn
}

#[test]
fn restores_portable_history_favorites_settings_and_media_and_keeps_a_complete_local_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let source = directory(tmp.path(), "source");
    let writer = seed(&source);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            source.join("favorites/documents/file.txt"),
            fs::Permissions::from_mode(0o750),
        )
        .unwrap();
    }
    writer
        .execute("INSERT INTO settings VALUES ('app.language','en'),('app.recording_pause',?)", [r#""recording""#])
        .unwrap();
    let formats = r#"[{"bundleId":"com.apple.Notes","name":"Notes","path":"/System/Applications/Notes.app","format":"plain"}]"#;
    writer.execute("INSERT INTO settings VALUES ('app.paste_format_rules',?)", [formats]).unwrap();
    let target = tmp.path().join("archive.zip");
    let manifest = archive::export(&source, &target).unwrap();
    assert_eq!(manifest.skipped_encrypted, 2);
    let mut archive = zip::ZipArchive::new(fs::File::open(&target).unwrap()).unwrap();
    let names: Vec<_> = archive.file_names().collect();
    assert!(names.contains(&"attachments/img_1234567890abcdef/截图.png"));
    assert!(!names.contains(&"favorites/extra") && !names.contains(&"attachments/private.txt"));
    assert!(!names.contains(&"attachments/notes/private-alias"));
    let raw = tmp.path().join("exported.db");
    std::io::copy(
        &mut archive.by_name(DB).unwrap(),
        &mut fs::File::create(&raw).unwrap(),
    )
    .unwrap();
    let exported = database::read(&raw).unwrap();
    assert_eq!(exported.query_row("SELECT count(*) FROM settings WHERE key='app.recording_pause'", [], |r| r.get::<_, usize>(0)).unwrap(), 0);
    assert_eq!(exported.query_row("SELECT count(*) FROM settings WHERE key IN ('app.translate_openai_key','app.update_etag','app.wake_hotkey_migrated')", [], |r|r.get::<_,usize>(0)).unwrap(),0);
    let bytes = fs::read(&raw).unwrap();
    for excluded in ["private-key", "private preview", "old-machine"] {
        assert!(!bytes
            .windows(excluded.len())
            .any(|chunk| chunk == excluded.as_bytes()));
    }

    let local = directory(tmp.path(), "active");
    let existing = crate::database::init_db(local.join(DB).to_str().unwrap()).unwrap();
    existing
        .execute(
            "INSERT INTO settings VALUES ('app.update_etag','this-machine'),('app.recording_pause',?)",
            [r#""paused""#],
        )
        .unwrap();
    fs::write(local.join("original"), b"complete original").unwrap();
    drop(existing);
    let (stage, _) = archive::prepare(&local, &target).unwrap();
    let stage = stage.keep();
    schedule(&local, &stage).unwrap();
    let safety = apply_requested(&local).unwrap().unwrap();
    finish(&local, &safety);
    assert_eq!(
        fs::read(safety.join("original")).unwrap(),
        b"complete original"
    );
    let restored = database::read(&local.join(DB)).unwrap();
    assert_eq!(
        database::counts(&restored, "clipboard_history").unwrap(),
        manifest.history
    );
    assert_eq!(
        database::counts(&restored, "favorites").unwrap(),
        manifest.favorites
    );
    let string = |sql| {
        restored
            .query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let image = "attachments/img_1234567890abcdef/截图.png";
    assert_eq!(
        string("SELECT content FROM clipboard_history"),
        local.join(image).to_str().unwrap()
    );
    for relative in [
        image,
        "attachments/notes/kept.txt",
        "favorites/documents/extra/kept.txt",
    ] {
        assert_eq!(
            fs::read(local.join(relative)).unwrap(),
            fs::read(source.join(relative)).unwrap()
        );
    }
    assert!(local.join("attachments/notes/empty").is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(local.join("favorites/documents/file.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o750
        );
    }
    assert_eq!(
        fs::read(
            local
                .join("favorites")
                .join(string("SELECT content FROM favorites"))
        )
        .unwrap(),
        b"favorite"
    );
    assert_eq!(
        string("SELECT title || tags FROM favorite_meta"),
        "Title[\"work\"]"
    );
    assert_eq!(
        string("SELECT value FROM settings WHERE key='app.update_etag'"),
        "this-machine"
    );
    assert_eq!(string("SELECT value FROM settings WHERE key='app.paste_format_rules'"), formats);
    assert_eq!(
        string("SELECT value FROM settings WHERE key='app.recording_pause'"),
        r#""paused""#
    );
    assert_eq!(
        string("SELECT value FROM settings WHERE key='app.language'"),
        "en"
    );
    assert_eq!(
        string("SELECT value FROM settings WHERE key='app.hotkey'"),
        "Ctrl+Z"
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT count(*) FROM settings WHERE key='app.translate_openai_key'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn restore_preserves_an_unreadable_local_pause_for_manual_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let local = directory(tmp.path(), "active");
    let stage = directory(tmp.path(), "stage");
    crate::database::init_db(local.join(DB).to_str().unwrap()).unwrap().execute(
        "INSERT INTO settings VALUES ('app.recording_pause', x'ff')", [],
    ).unwrap();
    crate::database::init_db(stage.join(DB).to_str().unwrap()).unwrap();
    database::merge_local(&stage, &local).unwrap();
    let restored = database::read(&stage.join(DB)).unwrap();
    let value: Vec<u8> = restored.query_row(
        "SELECT value FROM settings WHERE key='app.recording_pause'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(value, [0xff]);
}

#[test]
fn backup_snapshot_keeps_only_public_image_backups_and_committed_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let source = directory(tmp.path(), "source");
    let mut writer = crate::database::init_db(source.join(DB).to_str().unwrap()).unwrap();
    let public = "attachments/img_1111111111111111/cover\nphoto.png";
    let private = "attachments/img_2222222222222222/cover\nphoto.png";
    for (relative, bytes) in [(public, b"public".as_slice()), (private, b"private".as_slice())] {
        let path = source.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        writer.execute("INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,tags)
            VALUES ('image',?1,'Finder',1,'',?2)", rusqlite::params![
            path.to_str().unwrap(), if relative == private { "[\"密码\"]" } else { "[]" }
        ]).unwrap();
    }
    let tx = writer.transaction().unwrap();
    tx.execute("UPDATE clipboard_history SET preview='in progress'", []).unwrap();
    let target = tmp.path().join("photos.zip");
    let manifest = archive::export(&source, &target).unwrap();
    tx.rollback().unwrap();
    assert_eq!(manifest.skipped_encrypted, 1);
    let mut zip = zip::ZipArchive::new(fs::File::open(&target).unwrap()).unwrap();
    assert!(zip.by_name(public).is_ok());
    assert!(zip.by_name(private).is_err());

    let active = directory(tmp.path(), "active");
    drop(crate::database::init_db(active.join(DB).to_str().unwrap()).unwrap());
    let (stage, _) = archive::prepare(&active, &target).unwrap();
    let stage = stage.keep();
    schedule(&active, &stage).unwrap();
    let safety = apply_requested(&active).unwrap().unwrap();
    finish(&active, &safety);
    let reader = database::read(&active.join(DB)).unwrap();
    assert_eq!(reader.query_row("SELECT content,preview FROM clipboard_history", [], |r|
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap(),
        (active.join(public).to_str().unwrap().to_owned(), String::new()));
    assert_eq!(fs::read(active.join(public)).unwrap(), b"public");
    assert!(!active.join(private).exists());
    assert_eq!(reader.query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    assert_eq!(reader.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, u64>(0)).unwrap(),
               crate::database::DB_BUSY_TIMEOUT.as_millis() as u64);
}

#[test]
fn a_failed_exchange_preparation_keeps_the_live_database_and_attachments() {
    let tmp = tempfile::tempdir().unwrap();
    let local = directory(tmp.path(), "live");
    drop(seed(&local));
    let target = tmp.path().join("backup.zip");
    archive::export(&local, &target).unwrap();
    let (stage, _) = archive::prepare(&local, &target).unwrap();
    schedule(&local, stage.path()).unwrap();
    fs::write(stage.path().join(DB), b"corrupt").unwrap();
    let db = fs::read(local.join(DB)).unwrap();
    assert!(apply_requested(&local).is_err());
    assert_eq!(fs::read(local.join(DB)).unwrap(), db);
    assert_eq!(
        fs::read(local.join("favorites/documents/file.txt")).unwrap(),
        b"favorite"
    );
}

#[test]
fn an_older_database_is_migrated_in_staging_and_a_post_exchange_failure_can_be_rolled_back() {
    let tmp = tempfile::tempdir().unwrap();
    let live = directory(tmp.path(), "active");
    drop(seed(&live));
    let original = fs::read(live.join(DB)).unwrap();
    let old = tmp.path().join("legacy.db");
    let conn = Connection::open(&old).unwrap();
    conn.execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO schema_migrations(version) VALUES(1);
        CREATE TABLE clipboard_history(id INTEGER PRIMARY KEY,content_type TEXT NOT NULL,content TEXT NOT NULL,
            source_app TEXT NOT NULL,timestamp INTEGER NOT NULL,preview TEXT NOT NULL);
        INSERT INTO clipboard_history VALUES(1,'text','legacy','Notes',1,'legacy');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);").unwrap();
    drop(conn);
    let manifest = Manifest {
        schema_version: 1,
        app_version: "1.0".into(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        history: BTreeMap::from([("text".into(), 1)]),
        favorites: BTreeMap::new(),
        skipped_encrypted: 0,
    };
    let zip_path = tmp.path().join("legacy.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
    zip.start_file("manifest.json", SimpleFileOptions::default())
        .unwrap();
    serde_json::to_writer(&mut zip, &manifest).unwrap();
    zip.start_file(DB, SimpleFileOptions::default()).unwrap();
    zip.write_all(&fs::read(&old).unwrap()).unwrap();
    zip.finish().unwrap();
    let (stage, _) = archive::prepare(&live, &zip_path).unwrap();
    let stage = stage.keep();
    schedule(&live, &stage).unwrap();
    let safety = apply_requested(&live).unwrap().unwrap();
    let upgraded = database::read(&live.join(DB)).unwrap();
    assert_eq!(database::schema(&upgraded).unwrap(), 21);
    assert_eq!(
        upgraded
            .query_row("SELECT content FROM clipboard_history", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "legacy"
    );
    drop(upgraded);
    assert_eq!(apply_requested(&live).unwrap().unwrap(), safety);
    request_rollback(&safety).unwrap();
    assert!(complete_rollback(&live).unwrap());
    assert_eq!(fs::read(live.join(DB)).unwrap(), original);
    assert_eq!(
        fs::read(live.join("attachments/private.txt")).unwrap(),
        b"private attachment"
    );
}

#[test]
fn media_being_copied_without_a_committed_owner_is_not_archived() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "data");
    drop(seed(&root));
    let mut pending = crate::database::PendingAttachments::default();
    pending.protect(&root.join("favorites"));
    let zip = tmp.path().join("backup.zip");
    assert_eq!(
        archive::export(&root, &zip).unwrap_err().to_string(),
        "backup_busy"
    );
    assert!(!zip.exists());
    drop(pending);
    archive::export(&root, &zip).unwrap();
}

#[test]
fn a_failed_export_keeps_the_previous_archive_and_never_publishes_a_partial_file() {
    let tmp = tempfile::tempdir().unwrap();
    let source = directory(tmp.path(), "data");
    drop(seed(&source));
    let target = tmp.path().join("backup.zip");
    archive::export(&source, &target).unwrap();
    let before = fs::read(&target).unwrap();
    fs::remove_file(source.join("favorites/documents/file.txt")).unwrap();
    assert!(archive::export(&source, &target).is_err());
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn rejects_escaping_names_and_newer_schema_before_replacing_data() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "active");
    for (version, name) in [
        (21, "attachments/img_1234567890abcdef/../../../outside"),
        (22, "attachments/a"),
    ] {
        let path = tmp.path().join("invalid.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file("manifest.json", SimpleFileOptions::default())
            .unwrap();
        serde_json::to_writer(
            &mut zip,
            &Manifest {
                app_version: env!("CARGO_PKG_VERSION").into(),
                schema_version: version,
                exported_at: chrono::Utc::now().to_rfc3339(),
                history: BTreeMap::new(),
                favorites: BTreeMap::new(),
                skipped_encrypted: 0,
            },
        )
        .unwrap();
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"outside").unwrap();
        zip.finish().unwrap();
        let e = archive::prepare(&root, &path).unwrap_err();
        assert_eq!(
            e.to_string(),
            if version == 22 {
                "backup_schema"
            } else {
                "backup_invalid"
            }
        );
        assert!(!tmp.path().join("outside").exists());
    }
}
