use super::*;
use crate::database::ENCRYPT_PREFIX;
use crate::infrastructure::repository::migrations::run_migrations;

mod excerpts;

#[test]
fn thousands_of_attachment_names_match_literal_url_and_html_forms() {
    let root = std::env::temp_dir().join(format!("dewclip-attachments-{}", uuid::Uuid::new_v4()));
    let folder = root.join("attachments");
    std::fs::create_dir_all(&folder).unwrap();
    let mut paths: Vec<_> = (0_u64..8192)
        .map(|n| folder.join(format!("img_{:016x}.png", crate::database::stable_bytes_hash(&n.to_le_bytes()))))
        .collect();
    paths.extend(["first & second.png", "photo & cover.png"].map(|name| folder.join(name)));
    for path in &paths {
        std::fs::File::create(path).unwrap();
    }
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    tx.execute("INSERT INTO clipboard_history (content_type, content, html_content, timestamp, source_app, preview)
        VALUES ('rich_text', ?1, ?2, 1, 'Notes', '')",
        params![paths[8191].to_str().unwrap(), "<img src='first%20%26%20second.png'><img src='photo &amp; cover.png'>"],
    ).unwrap();
    SqliteClipboardRepository::queue_attachment_deletions(&tx, &paths, 0).unwrap();
    tx.commit().unwrap();
    repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
    let remaining: HashSet<_> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().path()).collect();
    assert_eq!(remaining, paths[8191..].iter().cloned().collect());
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM pending_attachment_deletions", [], |r| r.get::<_, usize>(0)).unwrap(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn batched_attachment_names_distinguish_image_backup_directories() {
    let paths: Vec<_> = (0..132).map(|n| {
        PathBuf::from(format!("attachments/img_{n:016x}/原图 & copy.png"))
    }).collect();
    let names = AttachmentNames::new(&paths).unwrap();
    let mut found = HashSet::new();
    for (index, value) in [
        (2, "img_0000000000000002/原图 & copy.png"),
        (65, "img_0000000000000041/%E5%8E%9F%E5%9B%BE%20%26%20copy.png"),
        (130, "img_0000000000000082/原图 &amp; copy.png"),
    ] {
        names.references(value, &mut found);
        assert_eq!(found, HashSet::from([index]));
        found.clear();
    }
}

fn search_repository(fixture: &str) -> SqliteClipboardRepository {
    let conn = Connection::open_in_memory().expect("open database");
    run_migrations(&conn).expect("migrate database");
    conn.execute_batch(fixture).expect("insert search fixture");
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    {
        let conn = repo.conn.lock().unwrap();
        let tags = conn
            .prepare("SELECT id, tags FROM clipboard_history")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for (id, json) in tags {
            repo.sync_entry_tags_with_conn(
                &conn,
                id,
                &serde_json::from_str::<Vec<String>>(&json).unwrap(),
            )
            .unwrap();
        }
    }
    repo
}

#[test]
fn text_dedup_candidates_include_other_types_and_all_rich_variants() {
    let repo = search_repository("INSERT INTO clipboard_history (id, content_type, content, timestamp, sort_at, source_app, preview) VALUES (1,'rich_text','same',1,1,'test',''), (2,'rich_text','same',2,2,'test',''), (3,'code','same',3,3,'test',''), (4,'file','same',4,4,'test','');");
    let conn = repo.conn.lock().unwrap();
    conn.execute("UPDATE clipboard_history SET content_hash = ?1", params![calc_text_hash("same") as i64]).unwrap();
    assert_eq!(repo.find_text_candidates_with_conn(&conn, "same").unwrap(), vec![3,2,1]);
    assert_eq!(repo.find_text_candidates_with_conn(&conn, "different").unwrap(), Vec::<i64>::new());
}

#[test]
fn captured_and_edited_text_keep_literal_storage_prefixes() {
    let repo = search_repository("INSERT INTO clipboard_history (id, content_type, content, timestamp, source_app, preview) VALUES (1,'text','plain:legacy',1,'test','plain:legacy');");
    let conn = repo.conn.lock().unwrap();
    assert_eq!(
        repo.get_entry_by_id_with_conn(&conn, 1)
            .unwrap()
            .unwrap()
            .content,
        "legacy"
    );
    for value in ["plain:hello", "enc1:hello", "dpapi:hello"] {
        let mut entry = repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap();
        entry.id = 0;
        entry.content = value.to_string();
        entry.preview = value.to_string();
        let id = repo.save_with_conn(&conn, &entry, None, None).unwrap();
        let saved = repo.get_entry_by_id_with_conn(&conn, id).unwrap().unwrap();
        assert_eq!(saved.content, value);
        assert_eq!(saved.preview, value);
        repo.decrypt_entry_with_conn(&conn, id).unwrap();
        assert_eq!(
            repo.get_entry_by_id_with_conn(&conn, id)
                .unwrap()
                .unwrap()
                .content,
            value
        );
        repo.update_entry_content_with_conn(&conn, id, "dpapi:edit", "plain:preview", None)
            .unwrap();
        let edited = repo.get_entry_by_id_with_conn(&conn, id).unwrap().unwrap();
        assert_eq!(edited.content, "dpapi:edit");
        assert_eq!(edited.preview, "plain:preview");
    }
}

#[test]
fn image_dedup_does_not_return_text_with_the_same_path() {
    let file = std::env::temp_dir().join(format!("dewclip-dedup-{}.png", uuid::Uuid::new_v4()));
    image::RgbImage::new(2, 2).save(&file).unwrap();
    let path = file.to_str().unwrap();
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    conn.execute("INSERT INTO clipboard_history (content_type, content, timestamp, source_app, preview) VALUES ('text',?1,1,'test','')", [path]).unwrap();
    let matched = repo
        .find_by_content_with_conn(&conn, path, Some("image"))
        .unwrap();
    std::fs::remove_file(file).unwrap();
    assert_eq!(matched, None);
}

#[test]
fn paste_reads_the_complete_saved_text_and_html_beyond_the_list_preview() {
    let repo = search_repository("");
    let text = format!("{}\nfinal line\t ", "正文".repeat(4096));
    let html = format!("<pre>{text}</pre>");
    let entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
        "id": 0, "created_at": 19, "timestamp": 20, "content_type": "rich_text",
        "content": text, "html_content": html, "source_app": "Notes",
        "preview": "正文", "is_pinned": false
    })).unwrap();
    let id = repo.save(&entry, None).unwrap();
    // 单项粘贴与顺序粘贴分别通过这两个入口读取记录。
    let full = repo.get_entry_content_with_html(id).unwrap().unwrap();
    assert_eq!(full, (text.clone(), "rich_text".into(), Some(html.clone()), 19));
    let queued = repo.get_entry_by_id(id).unwrap().unwrap();
    assert_eq!(queued.content, text);
    assert_eq!(queued.html_content.as_ref(), Some(&html));
    assert_eq!(queued.created_at, 19);
}

#[test]
fn failed_tag_sync_rolls_back_a_new_capture_and_its_earlier_tags() {
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    conn.execute_batch("CREATE TRIGGER reject_second_tag BEFORE INSERT ON entry_tags
        WHEN NEW.tag = 'second' BEGIN SELECT RAISE(ABORT, 'second tag rejected'); END;").unwrap();
    let entry = serde_json::from_value(serde_json::json!({
        "id": 0, "timestamp": 1, "content_type": "text", "content": "tagged",
        "source_app": "Notes", "preview": "tagged", "is_pinned": false,
        "tags": ["first", "second"]
    })).unwrap();
    assert!(repo.save_with_conn(&conn, &entry, None, None).unwrap_err().contains("second tag rejected"));
    let counts: (i64, i64) = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM clipboard_history), (SELECT COUNT(*) FROM entry_tags)",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(counts, (0, 0));
}

#[test]
fn failed_tag_sync_rolls_back_capture_update() {
    let repo = search_repository("INSERT INTO clipboard_history (id, content_type, content, timestamp, source_app, preview) VALUES (1,'text','original',1,'test','');");
    let conn = repo.conn.lock().unwrap();
    conn.execute_batch("CREATE TRIGGER reject_tag BEFORE INSERT ON entry_tags BEGIN SELECT RAISE(ABORT, 'cannot insert tag'); END;").unwrap();
    let mut entry = repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap();
    entry.content = "updated".into();
    entry.tags = vec!["example".into()];
    assert!(repo.save_with_conn(&conn, &entry, None, None).is_err());
    assert_eq!(
        repo.get_entry_by_id_with_conn(&conn, 1)
            .unwrap()
            .unwrap()
            .content,
        "original"
    );
}

#[test]
fn ocr_writeback_rejects_a_reused_id_and_an_edited_image() {
    use crate::domain::models::EntryVersion;
    let repo = search_repository("INSERT INTO clipboard_history (id, content_type, content, timestamp, created_at, source_app, preview, ocr_text) VALUES (1,'image','/before.png',1,1,'test','','previous');");
    let conn = repo.conn.lock().unwrap();
    let version =
        EntryVersion::from_entry(&repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap());
    repo.update_entry_content_with_conn(&conn, 1, "/after.png", "", None)
        .unwrap();
    assert_eq!(repo.get_ocr_text_with_conn(&conn, 1).unwrap(), None);
    assert!(!repo
        .store_ocr_for_version(&conn, &version, "stale")
        .unwrap());
    conn.execute("DELETE FROM clipboard_history WHERE id = 1", [])
        .unwrap();
    conn.execute("INSERT INTO clipboard_history (id, content_type, content, timestamp, created_at, source_app, preview) VALUES (1,'image','/before.png',2,2,'test','')", []).unwrap();
    assert!(!repo
        .store_ocr_for_version(&conn, &version, "stale")
        .unwrap());
    let fresh =
        EntryVersion::from_entry(&repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap());
    assert!(repo
        .store_ocr_for_version(&conn, &fresh, "current")
        .unwrap());
    assert_eq!(
        repo.get_ocr_text_with_conn(&conn, 1).unwrap().as_deref(),
        Some("current")
    );
}

#[test]
fn remote_image_writeback_updates_only_the_original_html() {
    use crate::domain::models::EntryVersion;
    let repo = search_repository(
        r#"INSERT INTO clipboard_history (id, content_type, content, timestamp, created_at, source_app, preview, html_content) VALUES (1,'rich_text','caption',1,1,'test','','<img src="remote.png">');"#,
    );
    let conn = repo.conn.lock().unwrap();
    let entry = repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap();
    let version = EntryVersion::from_entry(&entry);
    let html = entry.html_content.unwrap();
    let updated = repo
        .store_capture_html(&conn, &version, &html, r#"<img src="local.png">"#.into(), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        updated.html_content.as_deref(),
        Some(r#"<img src="local.png">"#)
    );
    assert_eq!(updated.content, "caption");
    assert!(repo
        .store_capture_html(&conn, &version, &html, "obsolete".into(), None)
        .unwrap()
        .is_none());
    repo.update_entry_content_with_conn(&conn, 1, "edited", "edited", None)
        .unwrap();
    assert!(repo
        .store_capture_html(&conn, &version, &html, "obsolete".into(), None)
        .unwrap()
        .is_none());
}

#[test]
fn image_lookup_reuses_capture_hash_and_keeps_hashless_paths() {
    let repo = search_repository("INSERT INTO clipboard_history (id, content_type, content, timestamp, source_app, preview, content_hash) VALUES (1,'image','/cached.png',1,'test','',123), (2,'image','/legacy.png',1,'test','',0);");
    let conn = repo.conn.lock().unwrap();
    assert_eq!(
        repo.find_image_capture_candidate(&conn, "/unavailable.png", Some(123))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        repo.find_image_capture_candidate(&conn, "/legacy.png", Some(42))
            .unwrap(),
        Some(2)
    );
    assert_eq!(
        repo.find_image_capture_candidate(&conn, "/cached.png", Some(42))
            .unwrap(),
        None
    );
}

fn search_ids(
    repo: &SqliteClipboardRepository,
    query: &str,
    limit: i32,
    tag_only: bool,
    note_only: bool,
) -> Vec<i64> {
    repo.search(query, limit, tag_only, note_only)
        .expect("search history")
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

const GENERAL_FIXTURE: &str = r#"
        INSERT INTO clipboard_history
            (id, content_type, content, source_app, timestamp, sort_at, preview, tags, note)
        VALUES
            (1, 'text', 'needle content', 'App', 100, 100, '', '["needle-a","needle-b","other"]', ''),
            (2, 'text', 'other', 'App', 90, 90, '', '["needle-a","needle-b"]', ''),
            (3, 'text', 'untagged needle', 'App', 80, 80, '', '[]', ''),
            (4, 'image', 'needle', 'App', 75, 75, 'needle', '[]', ''),
            (5, 'image', 'other', 'Needle App', 70, 70, '', '[]', ''),
            (6, 'text', 'other', 'App', 60, 60, '', '[]', 'needle note'),
            (7, 'rich_text', 'other', 'App', 50, 50, 'needle preview', '[]', '');
    "#;

#[test]
fn saving_a_session_image_copies_it_out_of_session_storage() {
    let data_dir = std::env::temp_dir().join(format!("dewclip-session-save-{}", std::process::id()));
    let session_dir = data_dir.join("session").join("attachments");
    std::fs::create_dir_all(&session_dir).unwrap();
    let png = b"\x89PNG\r\n\x1a\nnot really an image";
    let session_file = session_dir.join("img_1.png");
    std::fs::write(&session_file, png).unwrap();

    let repo = search_repository("");
    let entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
        "id": -1,
        "content_type": "image",
        "content": session_file.to_string_lossy(),
        "source_app": "App",
        "timestamp": 1,
        "preview": "",
        "is_pinned": true,
        "is_external": true,
    }))
    .unwrap();
    let id = {
        let conn = repo.conn.lock().unwrap();
        repo.save_with_conn(&conn, &entry, Some(&data_dir), None).unwrap()
    };
    let stored: String = repo
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT content FROM clipboard_history WHERE id = ?", [id], |row| row.get(0))
        .unwrap();
    let stored = std::path::Path::new(&stored);
    assert!(stored.starts_with(data_dir.join("attachments")), "{stored:?}");
    assert_eq!(std::fs::read(stored).unwrap(), png);

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn an_edited_image_is_not_found_as_its_original() {
    let dir = std::env::temp_dir().join(format!("dewclip-image-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let original = dir.join("original.png");
    let edited = dir.join("edited.png");
    std::fs::write(&original, b"\x89PNG original").unwrap();
    std::fs::write(&edited, b"\x89PNG edited").unwrap();
    let (original, edited) = (original.to_string_lossy().to_string(), edited.to_string_lossy().to_string());

    let repo = search_repository("");
    let entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
        "id": 0, "content_type": "image", "content": original, "source_app": "App",
        "timestamp": 1, "preview": "", "is_pinned": false, "is_external": true,
    }))
    .unwrap();
    let conn = repo.conn.lock().unwrap();
    let id = repo.save_with_conn(&conn, &entry, None, None).unwrap();

    repo.update_entry_content_with_conn(&conn, id, &edited, "", None).unwrap();

    assert_eq!(repo.find_by_content_with_conn(&conn, &original, Some("image")).unwrap(), None);
    assert_eq!(repo.find_by_content_with_conn(&conn, &edited, Some("image")).unwrap(), Some(id));
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_preserves_matching_fields_order_and_limit_without_duplicate_tag_rows() {
    let repo = search_repository(GENERAL_FIXTURE);
    assert_eq!(
        search_ids(&repo, " NeEdLe ", 20, false, false),
        vec![1, 2, 3, 5, 6, 7]
    );
    assert_eq!(search_ids(&repo, "needle", 2, false, false), vec![1, 2]);
    assert_eq!(
        search_ids(&repo, "needle", 0, false, false),
        Vec::<i64>::new()
    );
}

#[test]
fn search_matches_every_word_across_fields_and_pins_before_limiting() {
    let repo = search_repository("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<350)
        INSERT INTO clipboard_history(id,content_type,content,source_app,timestamp,sort_at,preview,is_pinned)
        SELECT i,'text','docker compose -f prod.yml ÜBER','Привет',i,i,'',i=1 FROM n;");
    assert_eq!(search_ids(&repo, "prod docker", 2, false, false), [1, 350]);
    assert_eq!(search_ids(&repo, "über ПРИВЕТ", 2, false, false), [1, 350]);
    assert!(search_ids(&repo, "docker missing", 5, false, false).is_empty());
    let mut session = repo.get_entry_by_id(350).unwrap().unwrap();
    session.id = -1;
    session.sort_at = 251;
    let mut pages = Vec::new();
    for offset in (0..400).step_by(80) {
        pages.extend(repo.search_page(Some("docker привет"), 80, offset, false, false, None, vec![&session], None)
            .unwrap().into_iter().map(|row| row.id));
    }
    let mut expected = vec![1];
    for id in (2..=350).rev() {
        expected.push(id);
        if id == 251 { expected.push(-1); }
    }
    assert_eq!(pages, expected);
}

#[test]
fn indexed_search_and_pagination_preserve_document_text_and_order() {
    use crate::infrastructure::repository::history_search_index::fill_batch;
    let repo = search_repository("");
    let document = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../README.zh-CN.md"));
    let paragraphs: Vec<_> = document.lines().filter(|line| !line.trim().is_empty()).collect();
    {
        let conn = repo.conn.lock().unwrap();
        let mut insert = conn.prepare(
            "INSERT INTO clipboard_history (id,content_type,content,source_app,preview,timestamp,sort_at)
             VALUES (?1,'text',?2,'DewClip',?2,?1,?1)"
        ).unwrap();
        for (index, text) in paragraphs.iter().enumerate() {
            insert.execute(params![index + 1, text]).unwrap();
        }
    }
    let queries = ["常用", "剪贴板", "记录", "macOS", "剪贴板 DewClip", "图"];
    let results = || queries.map(|term| search_ids(&repo, term, 1000, false, false));
    let original = results();
    assert!(original.iter().all(|hits| !hits.is_empty()));
    fill_batch(&repo.conn.lock().unwrap()).unwrap();
    assert_eq!(results(), original);
    while fill_batch(&repo.conn.lock().unwrap()).unwrap() != 0 {}
    assert_eq!(results(), original);

    let mut page_text = Vec::new();
    for offset in (0..paragraphs.len()).step_by(17) {
        let rows = repo.history_with_session(vec![], 17, offset as i32, None, ClipboardSortMode::Manual).unwrap();
        page_text.extend(rows.into_iter().map(|row| row.content));
    }
    assert_eq!(page_text, paragraphs.into_iter().rev().collect::<Vec<_>>());
}

#[test]
fn trigram_search_tracks_edits_sensitive_tags_and_other_connections() {
    use crate::infrastructure::repository::history_search_index::{candidates, fill_batch};
    let path = std::env::temp_dir().join(format!("dewclip-search-{}.db", uuid::Uuid::new_v4()));
    let db = Arc::new(Mutex::new(crate::database::init_db(path.to_str().unwrap()).unwrap()));
    let repo = SqliteClipboardRepository::new(db.clone());
    {
        let conn = db.lock().unwrap();
        conn.execute_batch("INSERT INTO clipboard_history (id,content_type,content,source_app,preview,timestamp)
            VALUES(1,'text','Original ÜBER 中文','Notes','',1),(2,'text','Original','Code','',2);").unwrap();
        assert!(candidates(&conn, &["original"]).unwrap().is_none());
        while fill_batch(&conn).unwrap() != 0 {}
        assert_eq!(candidates(&conn, &["original"]).unwrap().unwrap().len(), 2);
        assert_eq!(candidates(&conn, &["中文"]).unwrap().unwrap(), [1]);
        assert!(candidates(&conn, &["中"]).unwrap().is_none());
        conn.execute("UPDATE clipboard_history SET content='Updated Original ÜBER 中文' WHERE id=1", []).unwrap();
        assert!(candidates(&conn, &["updated"]).unwrap().unwrap().contains(&1));
        conn.execute("INSERT INTO entry_tags VALUES(2,'sensitive')", []).unwrap();
        while fill_batch(&conn).unwrap() != 0 {}
        assert_eq!(conn.query_row("SELECT count(*) FROM history_trigrams WHERE rowid=2", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
    assert_eq!(search_ids(&repo, "über 中文", 80, false, false), [1]);
    assert_eq!(search_ids(&repo, "中文", 80, false, false), [1]);
    assert!(search_ids(&repo, "中文本", 80, false, false).is_empty());
    assert_eq!(search_ids(&repo, "original", 80, false, false), [2, 1]);
    let other = Connection::open(&path).unwrap();
    assert_eq!(other.query_row("SELECT COUNT(*) FROM sqlite_schema WHERE name LIKE 'history_trigrams%'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    other.execute("UPDATE clipboard_history SET content='external change' WHERE id=1", []).unwrap();
    assert_eq!(search_ids(&repo, "external", 80, false, false), [1]);
    while fill_batch(&db.lock().unwrap()).unwrap() != 0 {}
    assert_eq!(search_ids(&repo, "original", 80, false, false), [2]);
    drop(other);
    drop(repo);
    drop(db);
    let reopened = crate::database::init_db(path.to_str().unwrap()).unwrap();
    while fill_batch(&reopened).unwrap() != 0 {}
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(reopened)));
    assert_eq!(search_ids(&repo, "external", 80, false, false), [1]);
    drop(repo);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn media_capture_matches_exact_paths_even_with_an_old_hash() {
    let repo = search_repository("INSERT INTO clipboard_history
        (id,content_type,content,content_hash,source_app,preview,timestamp)
        VALUES (1,'file','/downloads/report',42,'Finder','',1),
               (2,'video','/downloads/report',0,'Finder','',2);");
    let conn = repo.conn.lock().unwrap();
    assert_eq!(repo.find_by_content_with_conn(&conn, "/downloads/report", Some("file")).unwrap(), Some(1));
    assert_eq!(repo.find_by_content_with_conn(&conn, "/downloads/report", Some("video")).unwrap(), Some(2));
    assert_eq!(repo.find_by_content_with_conn(&conn, "/downloads/reports", Some("file")).unwrap(), None);
}

#[test]
fn words_can_match_recognized_image_text_and_application_together() {
    let repo = search_repository("INSERT INTO clipboard_history
        (content_type,content,source_app,preview,timestamp,ocr_text)
        VALUES ('image','image.png','Preview','','1','ЭКРАН снимок');");
    let hits = repo.search_filtered("preview экран", 5, false, false, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].ocr_match);
    assert!(!repo.search_filtered("preview", 5, false, false, None).unwrap()[0].ocr_match);
}

#[test]
fn general_search_matches_file_and_video_names_with_type_filters() {
    let repo = search_repository(
        r#"
            INSERT INTO clipboard_history
                (id, content_type, content, source_app, timestamp, sort_at, preview)
            VALUES
                (1, 'file', '/Documents/parent-only/REPORT.PDF', 'Finder', 30, 30, ''),
                (2, 'file', '/parent-only/first.txt' || char(10) || char(10) ||
                    ' C:\parent-only\报告[final].pdf ' || char(10), 'Finder', 20, 20, ''),
                (3, 'video', '/parent-only/报告.MOV', 'Finder', 10, 10, ''),
                (4, 'image', '/parent-only/报告.png', 'Finder', 5, 5, '');
            "#,
    );
    assert_eq!(search_ids(&repo, "report.pdf", 10, false, false), vec![1]);
    assert_eq!(search_ids(&repo, "报告", 10, false, false), vec![2, 3]);
    assert_eq!(search_ids(&repo, "报告.mov", 10, false, false), vec![3]);
    assert_eq!(search_ids(&repo, "[FINAL]", 10, false, false), vec![2]);
    assert!(search_ids(&repo, "parent-only", 10, false, false).is_empty());
    assert!(search_ids(&repo, "报告", 10, false, true).is_empty());
    assert!(search_ids(&repo, "报告", 10, true, false).is_empty());
    for (kind, id) in [("file", 2), ("video", 3)] {
        let matches = repo.search_filtered("报告", 10, false, false, Some(kind)).unwrap();
        assert_eq!(matches.iter().map(|entry| entry.id).collect::<Vec<_>>(), vec![id]);
    }
}

#[test]
#[cfg(not(feature = "portable"))]
fn file_search_matches_decoded_content() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, sort_at, preview)
             VALUES (1, 'file', 'plain:/private/Document.pdf', 'Finder', 1, 1, '');",
    );
    assert_eq!(search_ids(&repo, "document.pdf", 10, false, false), vec![1]);
    assert!(search_ids(&repo, "private", 10, false, false).is_empty());
}

#[test]
fn tag_search_keeps_case_insensitive_exact_matching_including_literal_wildcards() {
    let repo = search_repository(
        r#"
            INSERT INTO clipboard_history
                (id, content_type, content, source_app, timestamp, sort_at, preview, tags)
            VALUES
                (1, 'text', 'other', 'App', 100, 100, '', '["Work","WORK","work-extra"]'),
                (2, 'text', 'other', 'App', 90, 90, '', '["work"]'),
                (3, 'text', 'work', 'App', 80, 80, '', '["work-extra"]'),
                (4, 'text', 'other', 'App', 70, 70, '', '["work%"]');
        "#,
    );
    assert_eq!(search_ids(&repo, " WoRk ", 20, true, false), vec![1, 2]);
    assert_eq!(search_ids(&repo, "work", 1, true, false), vec![1]);
    assert_eq!(search_ids(&repo, "work%", 20, true, false), vec![4]);
    assert_eq!(search_ids(&repo, "wor", 20, true, false), Vec::<i64>::new());
}

#[test]
fn note_search_and_empty_query_behavior_are_preserved() {
    let repo = search_repository(GENERAL_FIXTURE);
    assert_eq!(search_ids(&repo, "needle", 20, false, true), vec![6]);
    assert_eq!(search_ids(&repo, " ", 20, false, true), vec![6]);
    assert!(search_ids(&repo, " ", 20, false, false).is_empty());
    assert!(search_ids(&repo, " ", 20, true, false).is_empty());
}

#[cfg(not(feature = "portable"))]
#[test]
fn search_still_scans_sensitive_records_and_decodes_legacy_storage() {
    // Legacy storage exercises decryption without accessing the system keychain.
    let repo = search_repository(
        r#"
            INSERT INTO clipboard_history
                (id, content_type, content, source_app, timestamp, sort_at, preview, tags, note)
            VALUES
                (1, 'text', 'plain:hidden needle', 'App', 100, 100, 'plain:hidden preview', '["password","project"]', 'needle note'),
                (2, 'text', 'needle', 'App', 90, 90, '', '["project"]', '');
        "#,
    );
    let results = repo.search("needle", 20, false, false).unwrap();
    assert_eq!(
        results.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(results[0].content, "hidden needle");
    assert_eq!(results[0].preview, "hidden preview");
    assert_eq!(search_ids(&repo, "project", 20, true, false), vec![1, 2]);
    assert_eq!(search_ids(&repo, "password", 20, true, false), vec![1]);
    assert_eq!(
        search_ids(&repo, "proj", 20, true, false),
        Vec::<i64>::new()
    );
    assert_eq!(search_ids(&repo, "needle", 20, false, true), vec![1]);
    assert_eq!(search_ids(&repo, "", 20, false, true), vec![1]);
}

#[test]
fn an_undecryptable_row_is_skipped_not_fatal() {
    // Valid envelope and base64, but not sealed with this device's key.
    let corrupt = format!("{ENCRYPT_PREFIX}{}", "A".repeat(48));
    assert!(encryption::decrypt_stored_value(&corrupt).is_err());
    let repo = search_repository(&format!(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, sort_at, preview, tags)
             VALUES
                 (1, 'text', 'one', 'App', 1, 1, 'one', '[]'),
                 (2, 'text', 'two', 'App', 2, 2, 'two', '[]'),
                 (3, 'text', 'three', 'App', 3, 3, 'three', '[]'),
                 (4, 'text', '{corrupt}', 'App', 4, 4, '{corrupt}', '[\"sensitive\"]'),
                 (5, 'text', '{corrupt}', 'App', 5, 5, '{corrupt}', '[]'),
                 (6, 'text', 'six', 'App', 6, 6, 'six', '[]');"
    ));
    let ids = |entries: Vec<ClipboardEntry>| entries.into_iter().map(|e| e.id).collect::<Vec<_>>();

    // The page is topped up past skipped rows, so paging still sees more.
    let first_page = repo
        .get_history_sorted(3, 0, None, ClipboardSortMode::Activity)
        .expect("one bad row must not fail the page");
    assert_eq!(ids(first_page), vec![6, 3, 2]);
    let all = repo
        .get_history_sorted(50, 0, None, ClipboardSortMode::Activity)
        .unwrap();
    assert_eq!(ids(all), vec![6, 3, 2, 1]);
    assert_eq!(ids(repo.get_history_since(2, 50, 0, None).unwrap()), vec![6, 3]);

    // Search (plain and encrypted-scan paths) skips them too.
    assert_eq!(search_ids(&repo, "app", 50, false, false), vec![6, 3, 2, 1]);

    // The unreadable rows are left as they were.
    let conn = repo.conn.lock().unwrap();
    let kept: i64 = conn
        .query_row("SELECT COUNT(*) FROM clipboard_history WHERE content = ?1", [&corrupt], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 2);
}
#[test]
fn general_search_treats_percent_and_underscore_literally() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, sort_at, preview, tags)
             VALUES (1, 'text', '100% a_b', 'App', 1, 1, '', '[]'),
                    (2, 'text', '1000 axb', 'App', 2, 2, '', '[]');",
    );
    assert_eq!(search_ids(&repo, "100%", 10, false, false), vec![1]);
    assert_eq!(search_ids(&repo, "a_b", 10, false, false), vec![1]);
}

#[test]
#[cfg(not(feature = "portable"))]
fn search_ranks_encrypted_full_text_before_a_full_plaintext_page() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, sort_at, preview, tags)
             VALUES (1, 'text', 'needle', 'App', 1, 1, 'needle', '[]');",
    );
    let body = format!("{}needle", "字".repeat(2500));
    let cipher = crate::infrastructure::encryption::encrypt_for_storage(&body).unwrap();
    repo.conn.lock().unwrap().execute(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, sort_at, preview)
             VALUES (2, 'rich_text', ?1, 'App', 2, 2, 'early preview')",
        [cipher],
    ).unwrap();
    {
        let conn = repo.conn.lock().unwrap();
        while crate::infrastructure::repository::history_search_index::fill_batch(&conn).unwrap() != 0 {}
        assert_eq!(conn.query_row("SELECT count(*) FROM history_trigrams WHERE rowid=2", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
    let hits = repo.search_filtered("needle", 1, false, false, Some("text")).unwrap();
    assert_eq!(hits[0].id, 2);
    assert_eq!(hits[0].content.chars().count(), 2001);
    assert_eq!(repo.get_entry_content(2).unwrap().as_deref(), Some(body.as_str()));
}

#[test]
fn mixed_pages_skip_unreadable_rows_without_repeating_visible_rows() {
    let repo = search_repository(
        "WITH RECURSIVE entries(id) AS (VALUES(1) UNION ALL SELECT id + 1 FROM entries WHERE id < 1050)
             INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, sort_at, preview)
             SELECT id, 'text', 'body', 'App', id, id, 'preview' FROM entries;
             UPDATE clipboard_history SET content = 'dpapi:unreadable' WHERE id = 1049;",
    );
    let mut session = repo.get_entry_by_id(46).unwrap().unwrap();
    session.id = -1;
    session.content_type = "rich_text".into();
    let fetch = |offset, limit| repo.history_with_session(
        vec![&session], limit, offset, Some("text"), ClipboardSortMode::Manual,
    ).unwrap().into_iter().map(|entry| entry.id).collect::<Vec<_>>();
    let all = fetch(0, 1100);
    assert_eq!(all.len(), 1050);
    let database = repo.history_with_session(vec![], 1100, 0, None, ClipboardSortMode::Manual).unwrap();
    let deep = repo.history_with_session(vec![], 10, 1000, None, ClipboardSortMode::Manual).unwrap();
    assert_eq!(deep.iter().map(|row| row.id).collect::<Vec<_>>(),
               database[1000..1010].iter().map(|row| row.id).collect::<Vec<_>>());
    assert!(fetch(0, 1001).len() > 1000);
    assert_eq!(fetch(1000, 6), all[1000..1006]);
    assert!(all.contains(&-1));
    assert!(!all.contains(&1049));
}

#[test]
fn next_history_offset_tracks_the_loaded_rows_after_insert_and_delete() {
    let repo = search_repository(
        "WITH RECURSIVE entries(id) AS (VALUES(1) UNION ALL SELECT id + 1 FROM entries WHERE id < 165)
             INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, created_at, sort_at, preview)
             SELECT id, 'text', 'body', 'App', id, id, id, 'preview' FROM entries;
             UPDATE clipboard_history SET content_type = 'image' WHERE id = 158;
             UPDATE clipboard_history SET content_type = 'rich_text' WHERE id = 155;
             UPDATE clipboard_history SET content = 'dpapi:unreadable' WHERE id = 154;",
    );
    let mut session = repo.get_entry_by_id(95).unwrap().unwrap();
    session.id = -1;
    session.content_type = "rich_text".into();
    let fetch = |offset| {
        repo.history_with_session(
            vec![&session], 81, offset, Some("text"), ClipboardSortMode::Manual,
        ).unwrap().into_iter().map(|entry| entry.id).collect::<Vec<_>>()
    };

    let mut expected: Vec<i64> = (1..=165).rev().filter(|id| ![158, 154].contains(id)).collect();
    expected.insert(expected.iter().position(|&id| id == 95).unwrap() + 1, -1);
    let mut loaded = fetch(0);
    assert_eq!(loaded, expected[..81]);
    // The extra result reports whether a page follows. It is not displayed.
    loaded.truncate(80);
    assert_eq!(fetch(loaded.len() as i32), expected[80..161]);
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute_batch(
            "DELETE FROM clipboard_history WHERE id IN (161, 157);
                 INSERT INTO clipboard_history
                     (id, content_type, content, source_app, timestamp, created_at, sort_at, preview)
                 VALUES (166, 'text', 'new copy', 'App', 166, 166, 166, 'new copy');",
        ).unwrap();
    }
    loaded.insert(0, 166);
    loaded.retain(|id| ![161, 157].contains(id));
    expected.insert(0, 166);
    expected.retain(|id| ![161, 157].contains(id));
    assert_eq!(loaded.len(), 79);
    assert_eq!(loaded, expected[..79]);
    assert_eq!(fetch(loaded.len() as i32), expected[79..160]);
    assert_eq!(fetch(159), expected[159..]);
    let backend = |limit, offset| repo.history_with_session(
        vec![&session], limit, offset, Some("text"), ClipboardSortMode::Manual,
    ).unwrap();
    let two_pages = backend(80, 0).into_iter().chain(backend(80, 80)).collect::<Vec<_>>();
    let contiguous = backend(160, 0);
    assert_eq!(two_pages.len(), contiguous.len());
    for (page_row, reference_row) in two_pages.iter().zip(&contiguous) {
        assert_eq!(serde_json::to_value(page_row).unwrap(), serde_json::to_value(reference_row).unwrap());
    }
}

#[test]
fn default_history_queries_use_the_display_order_index() {
    let repo = search_repository("");
    let conn = repo.history_connection().unwrap();
    let encoded = SqliteClipboardRepository::has_encoded_history_sql();
    let mut query = conn.prepare(&format!("EXPLAIN QUERY PLAN {encoded}")).unwrap();
    let steps = query.query_map([], |row| row.get::<_, String>(3)).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert!(steps.iter().any(|step| step.contains("idx_history_encoded")), "{steps:?}");
    for mode in [ClipboardSortMode::Manual, ClipboardSortMode::Activity] {
        for (kind, index) in [(None, "idx_history_display_order"), (Some("text"), "idx_history_type_display_order"), (Some("image"), "idx_history_type_display_order")] {
            let sql = SqliteClipboardRepository::history_page_sql(kind, mode, false);
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = stmt.query_map(
                rusqlite::named_params! { ":kind": kind, ":since": Option::<i64>::None, ":limit": 81, ":offset": 0 },
                |row| row.get::<_, String>(3),
            ).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap().join(" ");
            assert!(plan.contains(index), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }
}

#[test]
fn conditional_writebacks_reject_a_reused_id_and_image_edits_clear_ocr() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, created_at, preview, ocr_text)
             VALUES (1, 'image', '/tmp/before.png', 'Preview', 20, 20, 'before', 'old image text');",
    );
    assert!(!repo.update_entry_content_if_current(1, 10, "/tmp/other.png", "stale", None).unwrap());
    assert!(!repo.set_ocr_text_if_current(1, 10, "stale").unwrap());
    assert_eq!(repo.get_entry_content(1).unwrap().as_deref(), Some("/tmp/before.png"));
    assert_eq!(repo.get_ocr_text(1).unwrap().as_deref(), Some("old image text"));
    assert!(repo.update_entry_content_if_current(1, 20, "/tmp/after.png", "current", None).unwrap());
    assert_eq!(repo.get_ocr_text(1).unwrap(), None);
    assert!(repo.set_ocr_text_if_current(1, 20, "updated text").unwrap());
    assert_eq!(repo.get_ocr_text(1).unwrap().as_deref(), Some("updated text"));
}

#[test]
fn full_content_reads_distinguish_missing_rows_and_unreadable_html() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, source_app, timestamp, preview, html_content)
             VALUES (1, 'rich_text', 'complete body', 'Notes', 1, 'preview', 'dpapi:unreadable');",
    );
    assert!(repo.get_entry_content(404).unwrap().is_none());
    assert!(repo.get_entry_content_with_html(404).unwrap().is_none());
    assert_eq!(repo.get_entry_content(1).unwrap().as_deref(), Some("complete body"));
    assert!(repo.get_entry_content_with_html(1).is_err());
}

fn expire_history_now(conn: &Connection, root: &std::path::Path) -> usize {
    conn.execute("UPDATE deleted_history SET expires_at=0", []).unwrap();
    deletion::expire_deletions(conn, root, now_ms()).unwrap()
}

#[test]
fn expired_rich_text_queues_images_in_special_directories_and_keeps_shared_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("资料#1?");
    let attachments = root.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let unique = attachments.join("x.png");
    let shared = attachments.join("图片#1.png");
    for path in [&unique, &shared] {
        std::fs::write(path, include_bytes!("../../../../icons/tray-icon.png")).unwrap();
    }
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    let html = format!(
        "<img src='file://{}/x.png?v=1#preview'><img src='file://{}/图片%231.png'>",
        attachments.display(), attachments.display(),
    );
    conn.execute(
        "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,preview,is_pinned)
         VALUES ('rich_text','deleted',?,'Notes',1,'',0),('rich_text','kept',?,'Mail',2,'',1)",
        [html, format!("<img src='file://{}'>", shared.display())],
    ).unwrap();
    deletion::delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    assert_eq!(expire_history_now(&conn, &root), 1);
    let queued = conn.prepare("SELECT path FROM pending_attachment_deletions").unwrap()
        .query_map([], |row| row.get::<_,String>(0).map(PathBuf::from)).unwrap()
        .collect::<rusqlite::Result<HashSet<_>>>().unwrap();
    assert_eq!(queued, HashSet::from([unique.clone(), shared.clone()]));
    repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
    assert!(!unique.exists());
    assert!(shared.is_file());
}

#[test]
fn clear_history_expires_unreadable_html_and_queues_the_other_image() {
    let root = tempfile::tempdir().unwrap();
    let attachments = root.path().join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let image = attachments.join("img_1.png");
    std::fs::write(&image, include_bytes!("../../../../icons/tray-icon.png")).unwrap();
    let repo = search_repository(
        "INSERT INTO clipboard_history
                 (id, content_type, content, html_content, source_app, timestamp, preview)
             VALUES (1, 'rich_text', 'body', 'enc1:unreadable', 'Notes', 1, 'preview');",
    );
    let conn = repo.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, is_external)
             VALUES (2, 'image', ?1, 'Preview', 2, 'preview', 1)", [image.to_str().unwrap()],
    ).unwrap();
    let deleted = deletion::delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    assert_eq!(deleted.pending.count, 2);
    assert_eq!(conn.query_row("SELECT count(*) FROM clipboard_history", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    repo.sweep_attachment_deletions(&conn, root.path(), Vec::new(), std::iter::empty()).unwrap();
    assert!(image.exists());
    assert_eq!(expire_history_now(&conn, root.path()), 2);
    assert_eq!(conn.query_row("SELECT count(*) FROM deleted_history", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    let queued: String = conn.query_row("SELECT path FROM pending_attachment_deletions", [], |row| row.get(0)).unwrap();
    assert_eq!(PathBuf::from(queued), image);
    repo.sweep_attachment_deletions(&conn, root.path(), Vec::new(), std::iter::empty()).unwrap();
    assert!(!image.exists());
}

#[test]
fn named_finder_backups_survive_relocation_and_are_swept_independently() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("attachments");
    let source = root.path().join("Photo.png");
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    let mut paths = Vec::new();
    for size in [8, 16] {
        image::RgbImage::new(size, size).save(&source).unwrap();
        let (path, hash) = crate::database::copy_named_image(&source, &dir, None).unwrap();
        conn.execute("INSERT INTO clipboard_history (content_type, content, content_hash, timestamp, source_app, preview, is_external)
            VALUES ('image', ?, ?, 1, 'Finder', '', 1)", params![path.to_str().unwrap(), hash]).unwrap();
        let old_path = root.path().join("old").join(path.strip_prefix(root.path()).unwrap());
        assert_eq!(crate::database::resolve_entry_file_path(old_path.to_str().unwrap(), root.path()).as_ref(), Some(&path));
        paths.push(path);
    }
    let renamed = root.path().join("Second name.png");
    std::fs::copy(&source, &renamed).unwrap();
    let (same_pixels, hash) = crate::database::copy_named_image(&renamed, &dir, None).unwrap();
    assert_eq!(repo.find_image_capture_candidate(&conn, same_pixels.to_str().unwrap(), Some(hash)).unwrap(), None);
    assert_eq!(repo.find_image_capture_candidate(&conn, paths[1].to_str().unwrap(), Some(hash)).unwrap(), Some(2));
    let item = ConfirmedEntry { id: 1, created_at: 0, is_pinned: false };
    deletion::delete_history(&conn, &mut Default::default(), Some(&[item])).unwrap().unwrap();
    assert_eq!(expire_history_now(&conn, root.path()), 1);
    repo.sweep_attachment_deletions(&conn, root.path(), Vec::new(), std::iter::empty()).unwrap();
    assert!(!paths[0].exists());
    assert!(paths[1].is_file());
    assert!(source.is_file());
}

#[test]
fn inline_attachment_cleanup_waits_for_the_favorite_reference() {
    let root = std::env::temp_dir().join(format!("dewclip-inline-{}", uuid::Uuid::new_v4()));
    let attachments = root.join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let shared = attachments.join("img_1.png");
    let orphan = attachments.join("img_2.png");
    for path in [&shared, &orphan] {
        std::fs::write(path, b"attachment").unwrap();
    }
    let repo = search_repository("");
    let conn = repo.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, html_content)
             VALUES (1, 'rich_text', 'body', 'Notes', 1, 'preview', ?1)",
        [format!("<img src=\"file://{}\"><img src=\"file://{}\">", shared.display(), orphan.display())],
    ).unwrap();
    conn.execute(
        "INSERT INTO favorites (content_type, content, html_content, sort_order, created_at, updated_at)
             VALUES ('rich_text', 'body', ?1, 1, 1, 1)",
        [format!("<img src=\"file://{}\">", shared.display())],
    ).unwrap();
    deletion::delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    assert_eq!(expire_history_now(&conn, &root), 1);
    repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
    assert!(shared.exists());
    assert!(!orphan.exists());
    repo.queue_favorite_attachment_deletions(&conn, &root, Some(&format!("<img src=\"file://{}\">", shared.display()))).unwrap();
    conn.execute("DELETE FROM favorites", []).unwrap();
    repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
    assert!(!shared.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_replacement_cannot_cross_the_history_write_transaction() {
    let root = std::env::temp_dir().join(format!("dewclip-history-write-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("clipboard.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
    run_migrations(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, created_at, preview)
             VALUES ('text', 'original', 'Notes', 10, 10, 'original');",
    ).unwrap();
    let writer = Connection::open(&path).unwrap();
    let original = EntryIdentity { id: 1, created_at: 10 };
    let result = SqliteClipboardRepository::mutate_if_current(&conn, original, |tx| {
        writer.execute_batch(
            "BEGIN;
                 DELETE FROM clipboard_history WHERE id = 1;
                 INSERT INTO clipboard_history (content_type, content, source_app, timestamp, created_at, preview)
                 VALUES ('text', 'replacement', 'Notes', 20, 20, 'replacement');
                 COMMIT;",
        ).unwrap();
        assert_eq!(writer.last_insert_rowid(), original.id);
        tx.execute("DELETE FROM clipboard_history WHERE id = 1", [])
            .map_err(|error| error.to_string())
    });
    assert!(result.is_err());
    let content: String = conn
        .query_row("SELECT content FROM clipboard_history WHERE id = 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(content, "replacement");
    drop(writer);
    drop(conn);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn delayed_capture_update_keeps_a_replacement_unchanged() {
    let repo = search_repository(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
             VALUES (1, 'text', 'new copy', 'Notes', 20, 20, 'new copy');",
    );
    let mut captured = repo.get_entry_by_id(1).unwrap().unwrap();
    captured.created_at = 10;
    captured.content = "stale capture".into();
    let conn = repo.conn.lock().unwrap();
    assert!(repo.save_with_conn(&conn, &captured, None, None).is_err());
    assert_eq!(repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap().content, "new copy");
}

#[test]
fn delayed_paste_actions_leave_a_replacement_unchanged() {
    let repo = search_repository(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, sort_at, preview)
             VALUES (1, 'text', 'new copy', 'Notes', 20, 20, 20, 'new copy');",
    );
    let original = EntryIdentity { id: 1, created_at: 10 };
    assert_eq!(repo.apply_paste_history(original, false, true, None).unwrap(), None);
    repo.record_use_if_current(original).unwrap();
    let replacement = repo.get_entry_by_id(1).unwrap().unwrap();
    assert_eq!((replacement.use_count, replacement.last_used_at, replacement.sort_at), (0, 0, 20));
    assert_eq!(repo.apply_paste_history(original, true, false, None).unwrap(), None);
    assert_eq!(repo.get_entry_content(1).unwrap().as_deref(), Some("new copy"));
    let current = EntryIdentity::from_entry(&replacement);
    assert_eq!(repo.apply_paste_history(current, false, true, None).unwrap(), Some(PasteHistoryChange::MovedToTop));
    let updated = repo.get_entry_by_id(1).unwrap().unwrap();
    assert_eq!(updated.use_count, 1);
    assert!(updated.sort_at > 20);
}

#[test]
fn delayed_editor_save_keeps_a_replacement_unchanged() {
    let repo = search_repository(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
             VALUES (1, 'text', 'new copy', 'Notes', 20, 20, 'new copy');",
    );
    assert!(!repo.update_entry_content_if_current(1, 10, "old editor text", "old editor text", None).unwrap());
    assert_eq!(repo.get_entry_content(1).unwrap().as_deref(), Some("new copy"));
    assert_eq!(repo.get_entry_content_at(1, Some(10)).unwrap(), None);
    assert!(repo.update_entry_content_if_current(1, 20, "edited text", "edited text", None).unwrap());
    assert_eq!(repo.get_entry_content_at(1, Some(20)).unwrap().as_deref(), Some("edited text"));
}

#[test]
fn delayed_delete_and_pin_skip_a_replacement() {
    let repo = search_repository(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
             VALUES (1, 'text', 'new copy', 'Notes', 20, 20, 'new copy');",
    );
    let delete = |entry| deletion::delete_history(&repo.conn.lock().unwrap(), &mut Default::default(), Some(&[entry]));
    let original = ConfirmedEntry { id: 1, created_at: 10, is_pinned: false };
    assert!(!repo.set_pin_if_current(original.identity(), true).unwrap());
    assert!(!repo.get_entry_by_id(1).unwrap().unwrap().is_pinned);
    assert!(delete(original).unwrap_err().to_string().contains(SELECTION_CHANGED));
    assert_eq!(repo.get_entry_content(1).unwrap().as_deref(), Some("new copy"));
    let current = ConfirmedEntry { id: 1, created_at: 20, is_pinned: true };
    assert!(repo.set_pin_if_current(current.identity(), true).unwrap());
    assert_eq!(repo.apply_paste_history(current.identity(), true, false, None).unwrap(), Some(PasteHistoryChange::Used));
    assert!(repo.get_entry_by_id(1).unwrap().unwrap().is_pinned);
    assert_eq!(delete(current).unwrap().unwrap().pending.count, 1);
    assert!(repo.get_entry_by_id(1).unwrap().is_none());
}

#[test]
fn delayed_decryption_skips_a_replacement() {
    let repo = search_repository(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, created_at, preview)
             VALUES ('text', 'original', 'Notes', 10, 10, 'original');",
    );
    let original = EntryIdentity::from_entry(&repo.get_entry_by_id(1).unwrap().unwrap());
    let conn = repo.conn.lock().unwrap();
    deletion::delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, created_at, preview)
             VALUES ('text', 'plain:new copy', 'Notes', 20, 20, 'new copy')",
        [],
    ).unwrap();
    let replacement = EntryIdentity::from_entry(
        &repo.get_entry_by_id_with_conn(&conn, conn.last_insert_rowid()).unwrap().unwrap(),
    );
    assert_eq!(original.id, replacement.id);
    assert_ne!(original.created_at, replacement.created_at);

    let decrypt = |entry: EntryIdentity| {
        SqliteClipboardRepository::mutate_if_current(&conn, entry, |tx| {
            repo.decrypt_entry_with_conn(tx, entry.id)
        }).unwrap()
    };
    let read_stored = || conn.query_row(
        "SELECT content FROM clipboard_history WHERE id = ?", [replacement.id], |row| row.get::<_, String>(0),
    ).unwrap();
    assert_eq!(decrypt(original), None);
    assert_eq!(read_stored(), "plain:new copy");
    assert_eq!(decrypt(replacement), Some(()));
    assert_eq!(read_stored(), "new copy");
}

#[test]
fn sequential_paste_keeps_a_replacement_row_with_the_same_id() {
    let repo = search_repository(
        "INSERT INTO clipboard_history
                (content_type, content, source_app, timestamp, created_at, preview)
             VALUES ('text', 'before paste', 'Notes', 10, 10, 'before paste');",
    );
    let pasted = repo.get_entry_by_id(1).unwrap().unwrap();
    {
        let conn = repo.conn.lock().unwrap();
        deletion::delete_history(&conn, &mut Default::default(), None).unwrap().unwrap();
        conn.execute(
            "INSERT INTO clipboard_history
                    (content_type, content, source_app, timestamp, created_at, preview)
                 VALUES ('text', 'new copy', 'Notes', 20, 20, 'new copy')",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), pasted.id);
    }

    assert_eq!(repo.apply_paste_history(EntryIdentity::from_entry(&pasted), true, false, None).unwrap(), None);
    let replacement = repo
        .get_entry_by_id(pasted.id)
        .unwrap()
        .expect("replacement survives");
    assert_eq!(replacement.content, "new copy");
    assert_eq!(replacement.created_at, 20);

    let current = EntryIdentity::from_entry(&replacement);
    assert_eq!(repo.apply_paste_history(current, true, false, None).unwrap(), Some(PasteHistoryChange::Deleted));
    assert!(repo.get_entry_by_id(replacement.id).unwrap().is_none());
    assert_eq!(repo.apply_paste_history(current, true, false, None).unwrap(), None);
}

#[test]
fn pasted_attachment_cleanup_survives_reopening_the_database() {
    let root = std::env::temp_dir().join(format!("dewclip-delayed-{}", uuid::Uuid::new_v4()));
    let image = root.join("attachments/img_1.png");
    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
    std::fs::write(&image, b"attachment").unwrap();
    let db_path = root.join("clipboard.db");
    let conn = Connection::open(&db_path).unwrap();
    run_migrations(&conn).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, preview, is_external)
             VALUES (1, 'image', ?1, 'Preview', 1, 'preview', 1)",
        [image.to_str().unwrap()],
    ).unwrap();
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let pasted = repo.get_entry_by_id(1).unwrap().unwrap();
    assert_eq!(repo.apply_paste_history(EntryIdentity::from_entry(&pasted), true, false, Some(&root)).unwrap(), Some(PasteHistoryChange::Deleted));
    {
        let conn = repo.conn.lock().unwrap();
        repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
        assert!(image.exists());
    }
    drop(repo);

    let conn = Connection::open(db_path).unwrap();
    assert_eq!(conn.execute("UPDATE pending_attachment_deletions SET delete_after = 0", []).unwrap(), 1);
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let conn = repo.conn.lock().unwrap();
    repo.sweep_attachment_deletions(&conn, &root, Vec::new(), std::iter::empty()).unwrap();
    assert!(!image.exists());
    assert_eq!(conn.query_row("SELECT count(*) FROM pending_attachment_deletions", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    std::fs::remove_dir_all(root).unwrap();
}
