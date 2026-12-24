use super::*;
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, ClipboardSortMode, SqliteClipboardRepository};
use std::sync::{Arc, Mutex};

#[test]
fn schema_21_rows_survive_repeated_initialization_and_remain_searchable() {
    let conn = Connection::open_in_memory().unwrap();
    run_versioned_migrations(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history
                (id, content_type, content, html_content, source_app, source_app_path, timestamp,
                 created_at, last_used_at, sort_at, preview, is_pinned, pinned_order, tags,
                 use_count, content_hash, is_external, note, ocr_text)
             VALUES
                (1, 'text', '  ', NULL, 'Notes', '/Applications/Notes.app', 10, 8, 9, 10,
                 '··', 0, 19, '[\"work\"]', 3, 113, 0, 'kept', NULL),
                (2, 'rich_text', 'needle', '<b>needle</b>', 'Notes', NULL, 20, 18, 19, 20,
                 'needle', 1, 4, '[]', 1, 114, 0, '', NULL),
                (3, 'image', '/example/attachments/img_1.png', NULL, 'Preview', NULL, 30, 29, 0, 30,
                 'Image', 0, 0, '[]', 0, 115, 1, '', 'needle inside image');
             INSERT INTO entry_tags (entry_id, tag) VALUES (1, 'work');
             INSERT INTO favorites
                (id, content_type, content, html_content, preview, source_app, sort_order, created_at, updated_at)
             VALUES (7, 'rich_text', 'needle', '<b>needle</b>', 'needle', 'Notes', 2, 40, 41);
             INSERT INTO settings (key, value) VALUES ('app.persistent', 'false');",
    ).unwrap();

    fn rows(conn: &Connection, query: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = conn.prepare(query).unwrap();
        let columns = stmt.column_count();
        stmt.query_map([], |row| (0..columns).map(|column| row.get(column)).collect())
            .unwrap().collect::<Result<_>>().unwrap()
    }

    let queries = [
        "SELECT id, content_type, content, html_content, source_app, source_app_path, timestamp,
                    created_at, last_used_at, sort_at, preview, is_pinned, pinned_order, tags,
                    use_count, content_hash, is_external, note, ocr_text, tags_updated_at
             FROM clipboard_history ORDER BY id",
        "SELECT id, content_type, content, html_content, preview, source_app, sort_order,
                    created_at, updated_at FROM favorites ORDER BY id",
        "SELECT * FROM entry_tags ORDER BY entry_id, tag",
        "SELECT * FROM saved_tags ORDER BY name",
        "SELECT * FROM settings ORDER BY key",
        "SELECT * FROM schema_migrations ORDER BY version",
    ];
    let before: Vec<_> = queries.iter().map(|query| rows(&conn, query)).collect();
    for _ in 0..2 {
        run_migrations(&conn).unwrap();
        for (query, expected) in queries.iter().zip(&before) {
            assert_eq!(rows(&conn, query), *expected, "{query}");
        }
        assert_eq!(rows(&conn, "SELECT image_width, image_height FROM clipboard_history ORDER BY id"),
            vec![vec![rusqlite::types::Value::Null; 2]; 3]);
        assert_eq!(conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row.get::<_, i32>(0)).unwrap(), 21);
    }
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let history = repo.get_history_sorted(10, 0, None, ClipboardSortMode::Manual).unwrap();
    assert_eq!(history.iter().map(|entry| entry.id).collect::<Vec<_>>(), [2, 3, 1]);
    assert_eq!(history[2].preview, "··");
    assert!(history[0].html_content.is_none());
    assert_eq!(repo.get_entry_content_with_html(2).unwrap().unwrap().2.as_deref(), Some("<b>needle</b>"));
    let image = repo.search_filtered("needle", 1, false, false, Some("image")).unwrap();
    assert_eq!(image.len(), 1);
    assert_eq!(image[0].id, 3);
    assert!(image[0].ocr_match);
    assert_eq!(repo.search_filtered("needle", 1, false, false, Some("text")).unwrap()[0].id, 2);
}

#[test]
fn schema_21_adds_each_image_dimension_independently() {
    let conn = Connection::open_in_memory().unwrap();
    run_versioned_migrations(&conn).unwrap();
    conn.execute_batch(
        "ALTER TABLE clipboard_history ADD COLUMN image_width INTEGER;
             INSERT INTO clipboard_history (content_type, content, source_app, timestamp, preview, image_width)
             VALUES ('image', '/old/shot.png', 'Preview', 1, 'Image', 1024);",
    ).unwrap();
    for _ in 0..2 {
        run_migrations(&conn).unwrap();
        let dimensions = conn.query_row("SELECT image_width, image_height FROM clipboard_history", [], |row| {
            Ok((row.get::<_, Option<u32>>(0)?, row.get::<_, Option<u32>>(1)?))
        }).unwrap();
        assert_eq!(dimensions, (Some(1024), None));
        assert_eq!(conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row.get::<_, i32>(0)).unwrap(), 21);
    }
}

#[test]
fn schema_21_favorites_survive_the_meta_table_and_list_without_titles() {
    use crate::infrastructure::repository::favorites_repo;
    let conn = Connection::open_in_memory().unwrap();
    run_versioned_migrations(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO favorites
                (id, content_type, content, html_content, preview, source_app, sort_order, created_at, updated_at)
             VALUES
                (1, 'text', 'hello', NULL, 'hello', '', 1, 100, 100),
                (2, 'text', '  多行\n第二行  ', NULL, '多行 第二行', 'Notes', 2, 101, 150),
                (3, 'rich_text', 'bold', '<b>bold</b><img src=\"/x/attachments/a.png\">', 'bold', 'Pages', 3, 102, 102),
                (4, 'code', 'fn main() {}', NULL, 'fn main() {}', 'Xcode', 4, 103, 103),
                (5, 'url', 'https://example.com', NULL, 'https://example.com', 'Safari', 5, 104, 104),
                (6, 'text', '😀 emoji', NULL, '😀 emoji', '', 6, 105, 105),
                (7, 'text', 'enc1:looks-encrypted', NULL, 'enc1:looks-encrypted', '', 7, 106, 106),
                (8, 'image', 'f1/shot.png', NULL, 'Image', 'Preview', 8, 107, 107),
                (9, 'video', 'f2/clip.mov', NULL, 'Video', 'QuickTime', 9, 108, 108),
                (10, 'file', 'f3/a.pdf\nf3/b.pdf', NULL, 'a.pdf', 'Finder', 10, 109, 109);",
    ).unwrap();

    fn rows(conn: &Connection) -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content, html_content, preview, source_app, sort_order,
                        created_at, updated_at FROM favorites ORDER BY id",
        ).unwrap();
        stmt.query_map([], |row| (0..9).map(|column| row.get(column)).collect())
            .unwrap().collect::<Result<_>>().unwrap()
    }
    let before = rows(&conn);
    let versions = |conn: &Connection| -> i64 {
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row.get(0)).unwrap()
    };
    for _ in 0..2 {
        run_migrations(&conn).unwrap();
        assert_eq!(rows(&conn), before);
        assert_eq!(versions(&conn), 21, "application columns do not change the schema version");
        let flags = conn.prepare("SELECT is_encrypted FROM favorites ORDER BY id").unwrap()
            .query_map([], |row| row.get::<_, i64>(0)).unwrap()
            .collect::<Result<Vec<_>>>().unwrap();
        assert_eq!(flags, vec![0; 10], "preexisting favorites default to plaintext");
    }
    let listed = favorites_repo::list(&conn).unwrap();
    assert_eq!(listed.len(), 10);
    for favorite in &listed {
        assert_eq!(favorite.title, "");
        assert!(favorite.tags.is_empty());
    }
    assert_eq!(listed[6].content, "enc1:looks-encrypted");
    assert!(listed[2].html_content.is_none());
    assert_eq!(favorites_repo::get(&conn, 3).unwrap().unwrap().html_content.as_deref(), Some("<b>bold</b><img src=\"/x/attachments/a.png\">"));
    assert_eq!(rows(&conn), before, "listing writes nothing to favorites");
    conn.execute("UPDATE favorites SET is_encrypted = 1 WHERE id = 7", []).unwrap();
    run_migrations(&conn).unwrap();
    let flag: i64 = conn.query_row("SELECT is_encrypted FROM favorites WHERE id = 7", [], |row| row.get(0)).unwrap();
    assert_eq!(flag, 1);
    assert_eq!(versions(&conn), 21);
}

#[test]
fn migration_14_preserves_existing_order_and_backfills_creation_time() {
    let conn = Connection::open_in_memory().expect("open database");
    conn.execute_batch(
        "
            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_migrations(version) VALUES (12);
            CREATE TABLE entry_tags(entry_id INTEGER NOT NULL, tag TEXT NOT NULL, PRIMARY KEY(entry_id,tag));
            CREATE TABLE clipboard_history (
                id INTEGER PRIMARY KEY,
                content_type TEXT NOT NULL,
                content TEXT NOT NULL DEFAULT '',
                timestamp INTEGER NOT NULL,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                pinned_order INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO clipboard_history(id, content_type, timestamp)
                VALUES
                    (1, 'text', 1700000000123),
                    (2, 'text', 1700000000456);
            ",
    )
    .expect("create version 12 fixture");

    run_migrations(&conn).expect("run update migrations");

    let values: (i64, i64, i64) = conn
        .query_row(
            "SELECT created_at, sort_at, last_used_at
                 FROM clipboard_history WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("read migrated fields");
    assert_eq!(values, (1_700_000_000_123, 1_700_000_000_123, 0));
    let migrated_order: Vec<i64> = conn
        .prepare("SELECT id FROM clipboard_history ORDER BY sort_at DESC, id DESC")
        .expect("prepare migrated order query")
        .query_map([], |row| row.get(0))
        .expect("query migrated order")
        .collect::<Result<Vec<_>>>()
        .expect("collect migrated order");
    assert_eq!(migrated_order, vec![2, 1]);
    run_migrations(&conn).expect("reopen upgraded database");
    let preserved: i64 = conn.query_row(
        "SELECT count(*) FROM clipboard_history WHERE preview='' AND html_content IS NULL AND content=''",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(preserved, 2);
    let version: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("read schema version");
    assert_eq!(version, 21);
}

#[test]
fn history_lookup_plans() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    for (name, sql, indexes) in [
        ("retention", "SELECT id FROM clipboard_history AS history INDEXED BY idx_clipboard_history_recent WHERE is_pinned=0 AND (tags='[]' OR tags IS NULL) AND NOT EXISTS (SELECT 1 FROM entry_tags WHERE entry_id=history.id) AND sort_at<42 AND last_used_at<42 AND created_at<42 ORDER BY sort_at,id LIMIT 500", &["idx_clipboard_history_recent (sort_at<?)"][..]),
        ("dedup", "SELECT id FROM clipboard_history WHERE content_type='file' AND content_hash=3 UNION ALL SELECT id FROM clipboard_history WHERE content_type IN ('file','video') AND content_type='file' AND content='file.txt' LIMIT 1", &["idx_clipboard_history_type_hash (content_type=? AND content_hash=?)", "idx_history_media_content (content_type=? AND content=?)"][..]),
        ("typed search", "SELECT id FROM clipboard_history WHERE (CASE WHEN content_type='rich_text' THEN 'text' ELSE content_type END)='file' AND content LIKE '%x%' ORDER BY is_pinned DESC,(CASE WHEN is_pinned=1 THEN pinned_order ELSE 0 END) DESC,sort_at DESC,id DESC LIMIT 81", &["idx_history_type_display_order"][..]),
        ("tag lookup", "SELECT tag FROM entry_tags WHERE entry_id=3 ORDER BY tag", &["sqlite_autoindex_entry_tags_1"][..]),
        ("next pin order", "SELECT MAX(pinned_order) FROM clipboard_history WHERE is_pinned=1", &["idx_clipboard_history_sort_order"][..]),
    ] {
        let plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap()
            .query_map([], |r| r.get::<_, String>(3)).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        eprintln!("{name}: {}", plan.join(" | "));
        let plan = plan.join(" | ");
        for index in indexes { assert!(plan.contains(index), "{plan}"); }
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}

#[test]
fn newest_first_queries_walk_the_recent_index_instead_of_sorting() {
    let conn = Connection::open_in_memory().expect("open database");
    run_migrations(&conn).expect("run migrations");
    let plan = |sql: &str| -> String {
        conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("prepare plan")
            .query_map([], |row| row.get::<_, String>(3))
            .expect("query plan")
            .collect::<Result<Vec<_>>>()
            .expect("collect plan")
            .join(" | ")
    };

    // Shaped like the search query: a LIKE nothing can index, newest first.
    let search = plan(
        "SELECT ch.id FROM clipboard_history ch
             WHERE ch.content LIKE '%' || 'x' || '%' OR ch.note LIKE '%' || 'x' || '%'
             ORDER BY ch.sort_at DESC, ch.id DESC LIMIT 200",
    );
    assert!(search.contains("idx_clipboard_history_recent"), "{search}");
    assert!(!search.contains("TEMP B-TREE"), "{search}");

    // The encrypted-entry scan pages with a (sort_at, id) cursor.
    let batch = plan(
        "SELECT ch.id FROM clipboard_history ch
             WHERE ch.content LIKE 'enc1:%'
               AND ((ch.sort_at < 5) OR (ch.sort_at = 5 AND ch.id < 9))
             ORDER BY ch.sort_at DESC, ch.id DESC LIMIT 500",
    );
    assert!(batch.contains("idx_clipboard_history_recent (sort_at<?)"), "{batch}");
    assert!(!batch.contains("TEMP B-TREE"), "{batch}");
}

#[test]
fn migration_16_rescales_percent_sound_volume() {
    let conn = Connection::open_in_memory().expect("open database");
    conn.execute_batch(
        "
            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_migrations(version) VALUES (15);
            CREATE TABLE clipboard_history (id INTEGER PRIMARY KEY, note TEXT NOT NULL DEFAULT '');
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO settings(key, value) VALUES ('app.sound_volume', '70');
            ",
    )
    .expect("create version 15 fixture");

    run_versioned_migrations(&conn).expect("run update migrations");

    let volume = |conn: &Connection| -> f64 {
        conn.query_row(
            "SELECT value FROM settings WHERE key = 'app.sound_volume'",
            [],
            |row| row.get::<_, String>(0),
        )
        .expect("read volume")
        .parse()
        .expect("volume is a number")
    };
    assert!((volume(&conn) - 0.7).abs() < 1e-9);

    // Already on the 0-1 scale: untouched.
    conn.execute("UPDATE settings SET value = '0.5' WHERE key = 'app.sound_volume'", [])
        .unwrap();
    conn.execute("DELETE FROM schema_migrations WHERE version >= 16", []).unwrap();
    run_versioned_migrations(&conn).expect("rerun migration 16");
    assert!((volume(&conn) - 0.5).abs() < 1e-9);
}

#[test]
fn migration_18_moves_the_old_default_paste_method_to_auto() {
    let conn = Connection::open_in_memory().expect("open database");
    conn.execute_batch(
        "
            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_migrations(version) VALUES (17);
            CREATE TABLE clipboard_history (id INTEGER PRIMARY KEY, note TEXT NOT NULL DEFAULT '');
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO settings(key, value) VALUES ('app.paste_method', 'shift_insert');
            ",
    )
    .expect("create version 17 fixture");
    let method = |conn: &Connection| -> String {
        conn.query_row("SELECT value FROM settings WHERE key = 'app.paste_method'", [], |row| row.get(0))
            .expect("read paste method")
    };

    run_versioned_migrations(&conn).expect("run update migrations");
    assert_eq!(method(&conn), "auto");

    // Other choices are kept.
    for kept in ["ctrl_v", "game_mode"] {
        conn.execute("UPDATE settings SET value = ?1 WHERE key = 'app.paste_method'", [kept]).unwrap();
        conn.execute("DELETE FROM schema_migrations WHERE version >= 18", []).unwrap();
        run_versioned_migrations(&conn).expect("rerun migration 18");
        assert_eq!(method(&conn), kept);
    }
}

#[test]
fn migration_19_gives_the_rich_paste_hotkey_keys_to_plain_paste() {
    let conn = Connection::open_in_memory().expect("open database");
    conn.execute_batch(
        "
            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO schema_migrations(version) VALUES (18);
            CREATE TABLE clipboard_history (id INTEGER PRIMARY KEY, note TEXT NOT NULL DEFAULT '');
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            ",
    )
    .expect("create version 18 fixture");
    let setting = |conn: &Connection, key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0)).ok()
    };
    let rerun = |conn: &Connection, rich: Option<&str>, plain: Option<&str>| {
        conn.execute("DELETE FROM settings", []).unwrap();
        for (key, value) in [("app.rich_paste_hotkey", rich), ("app.plain_paste_hotkey", plain)] {
            if let Some(value) = value {
                conn.execute("INSERT INTO settings(key, value) VALUES (?1, ?2)", [key, value]).unwrap();
            }
        }
        conn.execute("DELETE FROM schema_migrations WHERE version >= 19", []).unwrap();
        run_versioned_migrations(conn).expect("run migration 19");
        assert_eq!(setting(conn, "app.rich_paste_hotkey"), None);
        setting(conn, "app.plain_paste_hotkey")
    };

    // Plain hotkey never set (no row) or cleared: it takes the rich keys.
    assert_eq!(rerun(&conn, Some("Alt+Shift+V"), None).as_deref(), Some("Alt+Shift+V"));
    assert_eq!(rerun(&conn, Some("Ctrl+Alt+V"), Some("")).as_deref(), Some("Ctrl+Alt+V"));
    // A cleared rich hotkey stays cleared instead of getting the new default.
    assert_eq!(rerun(&conn, Some(""), None).as_deref(), Some(""));
    // A plain hotkey the user set wins.
    assert_eq!(rerun(&conn, Some("Alt+Shift+V"), Some("Ctrl+Shift+B")).as_deref(), Some("Ctrl+Shift+B"));
    // Nothing to move on a fresh database: the seed adds the default.
    assert_eq!(rerun(&conn, None, None), None);
}
