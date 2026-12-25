use super::*;
use crate::infrastructure::repository::clipboard_repo::{
    ClipboardRepository, ClipboardSortMode, SqliteClipboardRepository,
};
use crate::infrastructure::repository::settings_repo::{
    SettingsRepository, SqliteSettingsRepository,
};

// 辅助函数：创建一个内存中的临时测试数据库
fn setup_test_db() -> Connection {
    init_db(":memory:").unwrap()
}

#[test]
fn existing_shortcuts_migrate_once_without_overwriting_custom_or_conflicting_bindings() {
    for (wake, sequential, expected) in [
        ("Alt+Z", "Alt+V", "Ctrl+Z"),
        ("Command+Y", "Alt+V", "Command+Y"),
        ("Option+Z", "Alt+V", "Option+Z"),
        ("", "Alt+V", ""),
        ("Alt+Z", "Ctrl+Z", "Alt+Z"),
        ("Alt+Z", "Control+KeyZ", "Alt+Z"),
    ] {
        let conn = setup_test_db();
        conn.execute("DELETE FROM settings WHERE key = ?1", [WAKE_HOTKEY_MIGRATED]).unwrap();
        conn.execute("UPDATE settings SET value = ?1 WHERE key = 'app.hotkey'", [wake]).unwrap();
        conn.execute("UPDATE settings SET value = ?1 WHERE key = 'app.sequential_hotkey'", [sequential]).unwrap();
        seed_defaults(&conn).unwrap();
        let read_wake = || SqliteSettingsRepository::get_raw(&conn, "app.hotkey").unwrap().unwrap();
        assert_eq!(read_wake(), expected);
        conn.execute("UPDATE settings SET value = 'Alt+V' WHERE key = 'app.sequential_hotkey'", []).unwrap();
        conn.execute("UPDATE settings SET value = 'Alt+Z' WHERE key = 'app.hotkey'", []).unwrap();
        seed_defaults(&conn).unwrap();
        assert_eq!(read_wake(), "Alt+Z");
    }
}

    #[test]
fn test_save_and_get_history() {
    let conn = setup_test_db();

    let entry = ClipboardEntry {
        id: 0,
        content_type: "text".to_string(),
        content: "Hello Integration Test".to_string(),
        html_content: None,
        source_app: "TestApp".to_string(),
        source_app_path: Some("/Applications/TestApp.app".to_string()),
        timestamp: 123456789,
        created_at: 123456789,
        last_used_at: 0,
        sort_at: 123456789,
        preview: "Hello...".to_string(),
        is_pinned: false,
        tags: vec![],
        note: String::new(),
        ocr_text: None,
        ocr_match: false,
        session_copied_at: None,
        matched_copy: None,
        match_excerpt: None,
        use_count: 0,
        is_external: false,
        pinned_order: 0,
        file_preview_exists: true,
        image_width: None,
        image_height: None,
    };

    let conn_arc = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(conn_arc);

    // 1. 测试保存
    let id = repo.save(&entry, None).expect("保存失败");
    assert!(id > 0);

    // 2. 测试获取
    let history = repo.get_history(10, 0, None).expect("获取历史失败");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "Hello Integration Test");
    assert_eq!(history[0].source_app, "TestApp");
    assert_eq!(history[0].created_at, 123456789);
    assert_eq!(history[0].sort_at, 123456789);
    assert_eq!(history[0].last_used_at, 0);

    repo.increment_use_count(id).expect("更新使用时间失败");
    let used = repo.get_history(10, 0, None).expect("重新获取历史失败");
    assert!(used[0].last_used_at > 0);
    assert_eq!(used[0].created_at, 123456789);
}

#[test]
fn test_history_sort_modes_keep_pinned_items_first() {
    let conn = setup_test_db();
    for (content, is_pinned, created_at, last_used_at, sort_at, use_count, pinned_order) in [
        ("pinned-activity", 1, 100, 20, 50, 1, 1),
        ("pinned-manual", 1, 200, 10, 40, 5, 2),
        ("normal-used", 0, 300, 30, 60, 10, 99),
        ("normal-created", 0, 400, 0, 70, 0, 0),
    ] {
        conn.execute(
            "INSERT INTO clipboard_history (
                    content_type, content, source_app, timestamp, preview, is_pinned,
                    created_at, last_used_at, sort_at, use_count, pinned_order
                 ) VALUES ('text', ?1, 'TestApp', ?2, ?1, ?3, ?4, ?5, ?2, ?6, ?7)",
            rusqlite::params![
                content,
                sort_at,
                is_pinned,
                created_at,
                last_used_at,
                use_count,
                pinned_order
            ],
        )
        .unwrap();
    }

    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let contents_for = |mode| {
        repo.get_history_sorted(10, 0, None, mode)
            .unwrap()
            .into_iter()
            .map(|entry| entry.content)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        contents_for(ClipboardSortMode::Activity),
        [
            "pinned-manual",
            "pinned-activity",
            "normal-created",
            "normal-used"
        ]
    );
    assert_eq!(
        contents_for(ClipboardSortMode::Created),
        [
            "pinned-manual",
            "pinned-activity",
            "normal-created",
            "normal-used"
        ]
    );
    assert_eq!(
        contents_for(ClipboardSortMode::LastUsed),
        [
            "pinned-manual",
            "pinned-activity",
            "normal-used",
            "normal-created"
        ]
    );
    assert_eq!(
        contents_for(ClipboardSortMode::Usage),
        [
            "pinned-manual",
            "pinned-activity",
            "normal-used",
            "normal-created"
        ]
    );
    assert_eq!(
        contents_for(ClipboardSortMode::Manual),
        [
            "pinned-manual",
            "pinned-activity",
            "normal-created",
            "normal-used"
        ]
    );
    // The plain text paste hotkey: newest copy first, pins have no say.
    assert_eq!(
        contents_for(ClipboardSortMode::Recent),
        [
            "normal-created",
            "normal-used",
            "pinned-activity",
            "pinned-manual"
        ]
    );
}

#[test]
fn test_settings_persistence() {
    let conn = setup_test_db();
    let conn_arc = Arc::new(Mutex::new(conn));
    let repo = SqliteSettingsRepository::new(conn_arc);

    // 测试设置保存
    repo.set("test_key", "test_value").unwrap();

    // 测试设置读取
    let val = repo.get("test_key").unwrap();
    assert_eq!(val, Some("test_value".to_string()));
}

#[test]
fn entry_files_are_found_after_the_data_folder_moved() {
    let root = std::env::temp_dir().join(format!("dewclip-entry-file-{}", uuid::Uuid::new_v4()));
    let data_dir = root.join("io.github.rexkev214.dewclip");
    std::fs::create_dir_all(data_dir.join("attachments")).unwrap();
    let moved = data_dir.join("attachments").join("img_1.png");
    std::fs::write(&moved, b"png").unwrap();
    let outside = root.join("photo.png");
    std::fs::write(&outside, b"png").unwrap();

    // Still where it was saved.
    let stored = outside.to_string_lossy().to_string();
    assert_eq!(resolve_entry_file_path(&format!(" {stored} "), &data_dir), Some(outside));
    // Saved under the old data folder, now in this one.
    let old_path = root.join("previous-data").join("attachments").join("img_1.png");
    assert_eq!(resolve_entry_file_path(&old_path.to_string_lossy(), &data_dir), Some(moved));
    // Gone from both.
    let gone = root.join("previous-data").join("attachments").join("img_2.png");
    assert_eq!(resolve_entry_file_path(&gone.to_string_lossy(), &data_dir), None);
    assert_eq!(resolve_entry_file_path("  ", &data_dir), None);
    // A deleted file of the user's own never resolves to an attachment
    // that only shares its name.
    let own = root.join("Downloads").join("img_1.png");
    assert_eq!(resolve_entry_file_path(&own.to_string_lossy(), &data_dir), None);

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn cleanup_keeps_an_attachment_until_all_pending_writes_finish() {
    let root = std::env::temp_dir().join(format!("dewclip-pending-{}", uuid::Uuid::new_v4()));
    let mut image_bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut image_bytes, image::ImageFormat::Png)
        .unwrap();
    let image_bytes = image_bytes.into_inner();
    let hash = super::stable_bytes_hash(&image_bytes);
    let mut first = super::PendingAttachments::default();
    let mut second = super::PendingAttachments::default();
    let path = first.write(&root, &image_bytes, "png", hash).unwrap();
    assert_eq!(
        second.write(&root, &image_bytes, "png", hash).unwrap(),
        path
    );
    assert_eq!(
        super::calc_image_hash(path.to_str().unwrap()),
        Some(hash as i64)
    );
    drop(first);
    assert!(super::is_attachment_pending(&path));
    drop(second);
    assert!(!super::is_attachment_pending(&path));
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(root).unwrap();
}
