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
        UPDATE settings SET value='Ctrl+Z' WHERE key='app.hotkey';").unwrap();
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
    writer.execute_batch(
        "UPDATE clipboard_history SET created_at=timestamp, sort_at=timestamp;
         INSERT INTO history_copies(entry_id,entry_created_at,slot,source_key,source_app,copied_at,first_copied_at)
         VALUES (1,11,0,'Preview','Preview',12,NULL),
                (2,12,0,'PrivateEditor','PrivateEditor',13,NULL);",
    ).unwrap();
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
    for excluded in ["private-key", "private preview", "old-machine", "PrivateEditor"] {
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
    assert_eq!(restored.query_row("SELECT count(*) FROM history_copies", [], |row| row.get::<_,usize>(0)).unwrap(), 2);
    assert_eq!(restored.query_row("SELECT copied_at FROM history_copies WHERE source_key='Preview'", [],
        |row| row.get::<_, i64>(0)).unwrap(), 12);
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
    assert_eq!(fs::read(local.join(image)).unwrap(), fs::read(source.join(image)).unwrap());
    assert!(!local.join("attachments/notes").exists());
    assert!(!local.join("favorites/documents/extra").exists());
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
fn export_ignores_pending_paths_and_unreferenced_files() {
    let tmp = tempfile::tempdir().unwrap();
    let source = directory(tmp.path(), "source");
    let writer = crate::database::init_db(source.join(DB).to_str().unwrap()).unwrap();
    let attachments = directory(&source, "attachments");
    let queued = attachments.join("queued.png");
    let kept = attachments.join("kept.png");
    for image in [&queued, &kept] {
        fs::write(image, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    }
    for path in [source.join("other/kept.png"), attachments.join("../kept.png"), queued] {
        writer.execute(
            "INSERT INTO pending_attachment_deletions(path,delete_after) VALUES (?,0)",
            [path.to_str().unwrap()],
        ).unwrap();
    }
    let target = tmp.path().join("archive.zip");
    archive::export(&source, &target).unwrap();
    let archive = zip::ZipArchive::new(fs::File::open(&target).unwrap()).unwrap();
    let names: Vec<_> = archive.file_names().collect();
    assert!(!names.contains(&"attachments/kept.png"));
    assert!(!names.contains(&"attachments/queued.png"));
}

#[test]
fn export_excludes_undoable_and_queued_images_and_keeps_public_owners() {
    use crate::infrastructure::repository::clipboard_repo::deletion::{delete_history, expire_deletions};
    let tmp = tempfile::tempdir().unwrap();
    let source = directory(tmp.path(), "source");
    let writer = crate::database::init_db(source.join(DB).to_str().unwrap()).unwrap();
    let folder = directory(&source, "attachments");
    let deleted = folder.join("img_deleted.png");
    let shared = folder.join("img_shared.png");
    let orphan = folder.join("img_orphan.png");
    for path in [&deleted, &shared, &orphan] {
        fs::write(path, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    }
    fs::hard_link(&deleted, folder.join("another_name.png")).unwrap();
    writer.execute(
        "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,created_at,preview,is_external,is_pinned)
         VALUES ('image',?1,'Finder',10,10,'removed picture',1,0),
                ('image',?2,'Finder',20,20,'shared picture',1,0),
                ('image',?2,'Finder',30,30,'pinned picture',1,1)",
        [deleted.to_str().unwrap(), shared.to_str().unwrap()],
    ).unwrap();
    writer.execute("UPDATE clipboard_history SET source_app='DiscardedEditor' WHERE is_pinned=0", []).unwrap();
    crate::infrastructure::repository::migrations::migrate_storage(&writer).unwrap();
    let deletion = delete_history(&writer, &mut Default::default(), None).unwrap().unwrap();
    assert_eq!(deletion.pending.count, 2);
    for name in ["during.zip", "after.zip"] {
        assert!(deleted.exists());
        let target = tmp.path().join(name);
        let manifest = archive::export(&source, &target).unwrap();
        assert_eq!(manifest.history["image"], 1);
        let mut archive = zip::ZipArchive::new(fs::File::open(&target).unwrap()).unwrap();
        let names: Vec<_> = archive.file_names().collect();
        assert!(!names.contains(&"attachments/img_deleted.png"));
        assert!(!names.contains(&"attachments/another_name.png"));
        assert!(names.contains(&"attachments/img_shared.png"));
        assert!(!names.contains(&"attachments/img_orphan.png"));
        let exported = tmp.path().join(format!("{name}.db"));
        std::io::copy(&mut archive.by_name(DB).unwrap(), &mut fs::File::create(&exported).unwrap()).unwrap();
        let db = database::read(&exported).unwrap();
        assert_eq!(db.query_row("SELECT group_concat(source_key) FROM history_copies", [],
            |r| r.get::<_,String>(0)).unwrap(), "Finder");
        assert!(!fs::read(&exported).unwrap().windows(b"DiscardedEditor".len()).any(|s| s == b"DiscardedEditor"));
        assert_eq!(db.query_row("SELECT count(*) FROM deleted_history", [], |r| r.get::<_, usize>(0)).unwrap(), 0);
        assert_eq!(db.query_row("SELECT count(*) FROM pending_attachment_deletions", [], |r| r.get::<_, usize>(0)).unwrap(), 0);
        if name == "during.zip" {
            assert_eq!(expire_deletions(&writer, &source, deletion.pending.expires_at).unwrap(), 2);
            assert_eq!(writer.query_row("SELECT count(*) FROM pending_attachment_deletions", [], |r| r.get::<_, usize>(0)).unwrap(), 2);
        }
    }
}

#[test]
fn expired_images_with_an_unavailable_key_leave_only_public_names_in_the_archive() {
    use crate::infrastructure::encryption;
    use crate::infrastructure::repository::clipboard_repo::deletion::{delete_history, expire_deletions};
    use base64::Engine;

    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "source");
    let folder = directory(&root, "attachments");
    let open = || crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let conn = open();
    let private = folder.join("private.png");
    let shared = folder.join("shared.png");
    for path in [&private, &shared] {
        fs::write(path, include_bytes!("../../../icons/tray-icon.png")).unwrap();
        // 使用另一把密钥写入真实密文，重开数据库的进程没有这把密钥。
        let mut key = [0; 32];
        let mut nonce = [0; 12];
        encryption::fill_random(&mut key).unwrap();
        encryption::fill_random(&mut nonce).unwrap();
        let sealed = encryption::aes_gcm_seal(&key, &nonce, &[], path.as_os_str().as_encoded_bytes()).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode([nonce.as_slice(), &sealed].concat());
        let cipher = format!("{}{encoded}", encryption::ENCRYPT_PREFIX);
        assert!(encryption::decrypt_stored_value(&cipher).is_err());
        conn.execute(
            "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,created_at,preview,is_external)
             VALUES ('image',?,'Preview',1,1,'',1)", [cipher],
        ).unwrap();
    }
    fs::hard_link(&shared, folder.join("private-name.png")).unwrap();
    let spelling = folder.join("SHARED.PNG");
    let public = if spelling.exists() { &spelling } else { &shared };
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,created_at,preview,is_pinned)
         VALUES ('image',?,'Finder',3,3,'',1)", [public.to_str().unwrap()],
    ).unwrap();
    let deletion = delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    drop(conn);
    let reopened = open();
    assert_eq!(expire_deletions(&reopened, &root, deletion.pending.expires_at).unwrap(), 2);
    assert_eq!(reopened.query_row("SELECT count(*) FROM pending_attachment_deletions", [],
        |r| r.get::<_, usize>(0)).unwrap(), 0);
    assert!(private.is_file() && shared.is_file());
    let target = tmp.path().join("public.zip");
    archive::export(&root, &target).unwrap();
    let zip = zip::ZipArchive::new(fs::File::open(target).unwrap()).unwrap();
    let names: Vec<_> = zip.file_names().filter(|n| n.starts_with("attachments/")).collect();
    assert_eq!(names, ["attachments/shared.png"]);
}

fn restore_archive(parent: &Path, target: &Path) -> PathBuf {
    restore_archive_to(directory(parent, "restored"), target)
}

fn restore_archive_to(active: PathBuf, target: &Path) -> PathBuf {
    drop(crate::database::init_db(active.join(DB).to_str().unwrap()).unwrap());
    let (stage, _) = archive::prepare(&active, target).unwrap();
    schedule(&active, &stage.keep()).unwrap();
    let safety = apply_requested(&active).unwrap().unwrap();
    finish(&active, &safety);
    active
}

#[cfg(unix)]
#[test]
fn undoable_images_do_not_replace_different_or_unreadable_project_files() {
    use crate::infrastructure::repository::clipboard_repo::deletion::delete_history;
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "current");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let attachments = directory(&root, "attachments");
    let project = directory(tmp.path(), "project");
    let external = directory(&project, "attachments");
    let changed = external.join("img_1.png");
    let unreadable = external.join("img_2.png");
    for path in [&changed, &unreadable] {
        let original = attachments.join(path.file_name().unwrap());
        image::RgbImage::new(1, 1).save(&original).unwrap();
        fs::copy(&original, path).unwrap();
        conn.execute(
            "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview)
             VALUES ('image',?,'Preview',1,'')", [original.to_str().unwrap()],
        ).unwrap();
    }
    let mut image = image::RgbImage::new(1, 1);
    image.put_pixel(0, 0, image::Rgb([1, 2, 3]));
    image.save(&changed).unwrap();
    let original = fs::read(attachments.join("img_1.png")).unwrap();
    let edited = fs::read(&changed).unwrap();
    assert_eq!(original.len(), edited.len());
    assert_ne!(original, edited);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(fs::read(&unreadable).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    let deleted = delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    assert_eq!(deleted.pending.count, 2);
    let files = format!("{}\n{}", changed.display(), unreadable.display());
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview)
         VALUES ('file',?,'Finder',2,'')", [&files],
    ).unwrap();
    let target = tmp.path().join("project.zip");
    archive::export(&root, &target).unwrap();
    let archive = zip::ZipArchive::new(fs::File::open(&target).unwrap()).unwrap();
    assert!(!archive.file_names().any(|name| name.starts_with("attachments/")));
    let active = restore_archive(tmp.path(), &target);
    let restored = database::read(&active.join(DB)).unwrap();
    let paths: String = restored.query_row("SELECT content FROM clipboard_history", [], |r| r.get(0)).unwrap();
    assert_eq!(paths, files);
}

#[test]
fn an_external_image_name_is_not_shortened_to_an_unrelated_attachment() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "current");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let original = directory(&root, "attachments").join("x.png");
    fs::write(&original, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    let project = directory(tmp.path(), "project");
    let edited = directory(&project, "attachments").join("x.png#edited");
    image::RgbImage::new(1, 1).save_with_format(&edited, image::ImageFormat::Png).unwrap();
    let html = format!("<img src='file://{}?v=1#preview'>", edited.display());
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Notes',1,'')", [&html],
    ).unwrap();
    let target = tmp.path().join("external.zip");
    archive::export(&root, &target).unwrap();
    let active = restore_archive(tmp.path(), &target);
    assert!(!active.join("attachments/x.png").exists());
    let restored = database::read(&active.join(DB)).unwrap();
    let body: String = restored.query_row("SELECT html_content FROM clipboard_history", [], |r| r.get(0)).unwrap();
    assert_eq!(body, html);
}

#[test]
fn old_attachment_paths_restore_as_openable_screenshots_and_named_finder_images() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "current");
    let old = tmp.path().join("旧目录");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let png = include_bytes!("../../../icons/tray-icon.png");
    let screenshot = crate::database::save_image_bytes_to_file(png, &root).unwrap();
    let original = tmp.path().join("访达\n原名.png");
    fs::write(&original, png).unwrap();
    let (named, _) = crate::database::copy_named_image(&original, &root.join("attachments"), None).unwrap();
    let paths = [Path::new(&screenshot), &named];
    for path in paths {
        let legacy = old.join(path.strip_prefix(&root).unwrap());
        assert_eq!(crate::database::resolve_entry_file_path(legacy.to_str().unwrap(), &root).as_deref(), Some(path));
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::copy(path, &legacy).unwrap();
        assert_eq!(crate::database::resolve_entry_file_path(legacy.to_str().unwrap(), &root).as_ref(), Some(&legacy));
        conn.execute(
            "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,is_external)
             VALUES ('image',?,'Finder',1,'',1)", [legacy.to_str().unwrap()],
        ).unwrap();
    }
    let target = tmp.path().join("old.zip");
    archive::export(&root, &target).unwrap();
    fs::remove_dir_all(&old).unwrap();
    let active = restore_archive(tmp.path(), &target);
    let restored = database::read(&active.join(DB)).unwrap();
    for (index, path) in paths.into_iter().enumerate() {
        let read = |db: &Connection| db.query_row("SELECT content FROM clipboard_history WHERE id=?",
            [index + 1], |row| row.get::<_, String>(0)).unwrap();
        let relative = path.strip_prefix(&root).unwrap();
        assert_eq!(Path::new(&read(&conn)), old.join(relative));
        let stored = read(&restored);
        assert_eq!(Path::new(&stored), active.join(relative));
        assert_eq!(fs::read(&stored).unwrap(), png.as_slice());
        image::open(&stored).unwrap();
    }
}

#[test]
fn rich_image_urls_survive_special_characters_in_both_data_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(&directory(tmp.path(), "a b (1)"), "资料#1?");
    let attachments = directory(&root, "attachments");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let png = include_bytes!("../../../icons/tray-icon.png");
    let names = ["图片#1.png", "图片#2.png", "x.png", "fallback.png"];
    for name in names {
        fs::write(attachments.join(name), png).unwrap();
    }
    let html = |dir: &Path| format!(
        "<img src='file://{0}/attachments/图片%231.png'><img src='file://{0}/attachments/x.png?v=1#preview'><img src='file://{0}/attachments/图片#2.png'>",
        dir.display()
    );
    let source = html(&root)
        .replacen("资料#1?", "资料%231%3F", 1)
        .replacen("a b (1)/资料#1?", "a%20b%20(1)/%E8%B5%84%E6%96%99%231%3F", 1);
    let source = crate::services::clipboard::attach_rich_image_fallback(
        &source, attachments.join("fallback.png").to_str().unwrap(),
    );
    assert_eq!(crate::services::clipboard::embed_local_images(&source).matches("data:image/png;").count(), 3);
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Notes',1,'')", [source],
    ).unwrap();
    let target = tmp.path().join("rich.zip");
    archive::export(&root, &target).unwrap();
    drop(conn);
    fs::remove_dir_all(&root).unwrap();
    for (name, encoded) in [("恢复?2#", "恢复%3F2%23"), ("满%20减", "满%2520减"), ("A&B'x", "A%26B%27x")] {
        let active = restore_archive_to(directory(tmp.path(), name), &target);
        let restored = database::read(&active.join(DB)).unwrap();
        let body: String = restored.query_row("SELECT html_content FROM clipboard_history", [], |r| r.get(0)).unwrap();
        let (inline, fallback) = crate::services::clipboard::split_rich_html_and_image_fallback(&body);
        assert_eq!(inline, html(&tmp.path().join(encoded)));
        assert_eq!(Path::new(&fallback.unwrap()), active.join("attachments/fallback.png"));
        for file in names {
            assert_eq!(fs::read(active.join("attachments").join(file)).unwrap(), png.as_slice());
        }
        assert_eq!(crate::services::clipboard::embed_local_images(&inline).matches("data:image/png;").count(), 3);
    }
}

#[test]
fn missing_rich_image_after_archive_path_rewrite_preserves_the_previous_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "资料#1?");
    let image = directory(&root, "attachments").join("x.png");
    fs::write(&image, include_bytes!("../../../icons/tray-icon.png")).unwrap();
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Notes',1,'')",
        [format!("<img src='file://{}?v=1#preview'>", image.display())],
    ).unwrap();
    let target = tmp.path().join("previous.zip");
    archive::export(&root, &target).unwrap();
    let before = fs::read(&target).unwrap();
    fs::remove_file(image).unwrap();
    assert_eq!(archive::export(&root, &target).unwrap_err().to_string(), "backup_media");
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn rich_images_direct_favorite_files_and_whole_favorite_folders_survive_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "source");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let attachments = directory(&root, "attachments");
    let favorites = directory(&root, "favorites");
    let folder = directory(&favorites, "project");
    directory(&folder, "empty");
    fs::write(folder.join("notes.txt"), b"notes").unwrap();
    fs::write(favorites.join("report.txt"), b"report").unwrap();
    let png = include_bytes!("../../../icons/tray-icon.png");
    fs::write(attachments.join("local image.png"), png).unwrap();
    fs::write(attachments.join("fallback.png"), png).unwrap();
    fs::write(favorites.join("cover.png"), png).unwrap();
    let html = |images: &Path, covers: &Path| format!(
        "<img src=\"file://{}/attachments/local%20image.png?v=1#preview\"><img src=\"file://{}/favorites/cover.png\">",
        images.display(), covers.display()
    );
    let rich = |dir: &Path| crate::services::clipboard::attach_rich_image_fallback(
        "with fallback", dir.join("attachments/fallback.png").to_str().unwrap(),
    );
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Notes',1,''),('file',?,NULL,'Finder',2,'')",
        [html(&tmp.path().join("old"), &root), favorites.join("report.txt").to_string_lossy().into_owned()],
    ).unwrap();
    conn.execute(
        "INSERT INTO favorites(content_type,content,html_content,sort_order,created_at,updated_at)
         VALUES ('file','project',NULL,1,1,1),('rich_text','with fallback',?,2,2,2)", [rich(&root)],
    ).unwrap();
    let target = tmp.path().join("rich.zip");
    archive::export(&root, &target).unwrap();
    let active = restore_archive(tmp.path(), &target);
    let restored = database::read(&active.join(DB)).unwrap();
    let field = |sql| restored.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
    let body = field("SELECT html_content FROM clipboard_history WHERE content_type='rich_text'");
    assert_eq!(body, html(&active, &active).replace("local%20image", "local image"));
    assert_eq!(crate::services::clipboard::embed_local_images(&body).matches("data:image/png;").count(), 2);
    assert_eq!(field("SELECT html_content FROM favorites WHERE content_type='rich_text'"), rich(&active));
    assert_eq!(fs::read(active.join("attachments/fallback.png")).unwrap(), png.as_slice());
    let report = field("SELECT content FROM clipboard_history WHERE content_type='file'");
    assert_eq!(Path::new(&report), active.join("favorites/report.txt"));
    assert_eq!(fs::read(&report).unwrap(), b"report");
    assert!(active.join("favorites/project/empty").is_dir());
    assert_eq!(fs::read(active.join("favorites/project/notes.txt")).unwrap(), b"notes");
}

#[test]
fn missing_legacy_and_direct_favorite_files_are_optional_but_owned_attachments_are_required() {
    let tmp = tempfile::tempdir().unwrap();
    let root = directory(tmp.path(), "source");
    let conn = crate::database::init_db(root.join(DB).to_str().unwrap()).unwrap();
    let old = tmp.path().join("old/attachments/photo.png");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(old.with_file_name("gone.png"), include_bytes!("../../../icons/tray-icon.png")).unwrap();
    fs::write(directory(&root, "attachments").join("photo.png"), include_bytes!("../../../icons/tray-icon.png")).unwrap();
    let files = format!("{}\n{}.gone\n{}", old.display(), old.display(), root.join("favorites/gone.txt").display());
    let address = old.to_string_lossy().replace("photo.png", "p%68oto.png");
    let html = format!(
        "<img src='file://{address}?v=1'><img src='file://{address}.bak'><img src='{0}'><img src='{0}.bak'>",
        old.display(),
    );
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview)
         VALUES ('image',?,'Preview',1,''),('file',?,'Finder',2,'')",
        [tmp.path().join("old/attachments/gone.png").to_str().unwrap(), &files],
    ).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview)
         VALUES ('rich_text','body',?,'Notes',3,'')", [html],
    ).unwrap();
    let target = tmp.path().join("missing.zip");
    assert_eq!(archive::export(&root, &target).unwrap().history.len(), 3);
    let active = restore_archive(tmp.path(), &target);
    let restored = database::read(&active.join(DB)).unwrap();
    assert_eq!(database::counts(&restored, "clipboard_history").unwrap().len(), 3);
    let files: String = restored.query_row("SELECT content FROM clipboard_history WHERE content_type='file'",
        [], |row| row.get(0)).unwrap();
    assert!(files.lines().any(|name| name == format!("{}.gone", old.display())));
    let body: String = restored.query_row("SELECT html_content FROM clipboard_history WHERE content_type='rich_text'",
        [], |row| row.get(0)).unwrap();
    assert_eq!(body, format!(
        "<img src='file://{0}?v=1'><img src='file://{address}.bak'><img src='{0}'><img src='{1}.bak'>",
        active.join("attachments/photo.png").display(), old.display(),
    ));
    assert!(active.join("attachments/photo.png").is_file());
    assert!(!active.join("attachments/gone.png").exists());
    conn.execute("UPDATE clipboard_history SET content=? WHERE content_type='image'",
        [root.join("attachments/gone.png").to_str().unwrap()]).unwrap();
    assert_eq!(archive::export(&root, &target).unwrap_err().to_string(), "backup_media");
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
    assert_eq!(upgraded.query_row("SELECT first_copied_at FROM history_copies WHERE source_key='Notes'",
        [], |r| r.get::<_,i64>(0)).unwrap(), 1);
    assert_eq!(
        upgraded
            .query_row("SELECT content FROM clipboard_history", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "legacy"
    );
    {
        use crate::infrastructure::repository::clipboard_repo::{
            filter::{DateField, HistoryFilter}, SqliteClipboardRepository,
        };
        let repo = SqliteClipboardRepository::new(std::sync::Arc::new(std::sync::Mutex::new(upgraded)));
        let filter = HistoryFilter {
            source_key: Some("Notes".into()), date_field: DateField::First, from: Some(1), to: Some(2),
        };
        let rows = repo.search_page(None, 80, 0, false, false, None, vec![], Some(&filter)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "legacy");
    }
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
