use super::*;
use crate::app::commands::history_cmd::prepare_list_item;
use crate::infrastructure::repository::history_search_index::fill_batch;

fn add(repo: &SqliteClipboardRepository, id: i64, kind: &str, content: &str, preview: &str) {
    repo.conn.lock().unwrap().execute(
        "INSERT INTO clipboard_history(id, content_type, content, source_app, timestamp, created_at, sort_at, preview)
         VALUES (?1, ?2, ?3, 'Notes', ?1, ?1, ?1, ?4)",
        params![id, kind, content, preview],
    ).unwrap();
}

fn find(repo: &SqliteClipboardRepository, term: &str) -> Vec<ClipboardEntry> {
    repo.search_filtered(term, 80, false, false, None).unwrap()
}

#[test]
fn first_hidden_word_in_original_text_wins_unless_any_word_is_visible() {
    let repo = search_repository("");
    let prefix = "开头".repeat(1500);
    let body = format!("{prefix}账款由财务\n统一寄出。{}发票", "记录".repeat(200));
    add(&repo, 1, "rich_text", &body, "会议摘要");
    for indexed in [false, true] {
        if indexed {
            while fill_batch(&repo.conn.lock().unwrap()).unwrap() != 0 {}
        }
        for term in ["财务 会议", "开头 财务"] {
            let rows = find(&repo, term);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].match_excerpt.is_none());
        }
        let mut rows = find(&repo, "Notes 发票 财务");
        assert_eq!(rows.len(), 1);
        prepare_list_item(&mut rows[0], std::path::Path::new(""));
        let hit = rows[0].match_excerpt.as_ref().unwrap();
        assert_eq!(hit.source, "content");
        assert!(hit.text.starts_with('…') && hit.text.ends_with('…'));
        assert!(hit.text.contains("账款由财务\n统一寄出。"));
        assert!(!hit.text.contains("发票"));
        assert!(hit.text.chars().count() <= 200);
        assert!(!rows[0].content.contains("财务"));
        assert!(rows[0].content.ends_with("[Truncated for speed]"));
        let wire = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(wire["match_excerpt"]["text"], hit.text);
        let roundtrip: ClipboardEntry = serde_json::from_value(wire).unwrap();
        assert!(roundtrip.match_excerpt.is_none());
        assert!(!format!("{hit:?}").contains("财务"));
    }
    assert!(repo.get_history(1, 0, None).unwrap()[0]
        .match_excerpt
        .is_none());
    assert!(repo
        .get_entry_by_id(1)
        .unwrap()
        .unwrap()
        .match_excerpt
        .is_none());
}

#[test]
fn match_across_list_boundary_and_ascii_after_nul_are_found() {
    let repo = search_repository("");
    add(&repo, 1, "url", &format!("{}发票", "汉".repeat(1999)), "");
    add(
        &repo,
        2,
        "code",
        &format!("{}\0A Gamma", "y".repeat(2001)),
        "code",
    );
    add(
        &repo,
        3,
        "text",
        &format!("{}\0Gamma", "x".repeat(1990)),
        "text",
    );
    let rows = find(&repo, "发票");
    assert!(rows[0]
        .match_excerpt
        .as_ref()
        .unwrap()
        .text
        .ends_with("发票"));
    let rows = find(&repo, "gamma");
    assert_eq!(rows.len(), 2);
    assert!(rows[0].match_excerpt.is_none());
    assert!(rows[1]
        .match_excerpt
        .as_ref()
        .unwrap()
        .text
        .ends_with("\0A Gamma"));
}

#[test]
fn lowercasing_keeps_original_offsets_and_edges_do_not_split_graphemes() {
    let repo = search_repository("");
    let prefix = "İK".repeat(1600);
    let family = "👨‍👩‍👧‍👦";
    let left = "早".repeat(38);
    let right = "晚".repeat(154);
    for emoji in [family, "👩🏽‍💻", "🇹🇼"] {
        let content = format!("{prefix}{emoji}{left}BiLl{right}{family}结束");
        add(&repo, 1, "text", &content, "");
        let rows = find(&repo, "bill");
        let hit = &rows[0].match_excerpt.as_ref().unwrap().text;
        assert!(hit.contains("BiLl"));
        assert!(
            hit.starts_with(&format!("…{left}")) || hit.starts_with(&format!("…{emoji}{left}"))
        );
        assert!(hit.ends_with("晚…") || hit.ends_with(&format!("{family}…")));
        assert!(hit.chars().count() <= 200);
        repo.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM clipboard_history", [])
            .unwrap();
    }
}

#[test]
fn image_hits_use_only_recognized_text_and_ignore_unreadable_rows() {
    let repo = search_repository(
        "INSERT INTO clipboard_history(content_type, content, source_app, timestamp, preview, ocr_text)
         VALUES ('image','pic.png','Preview',1,'Image','订单号 20261225'||char(10)||'发票已寄出'),
                ('image','enc1:unreadable','Preview',2,'Image','发票'),
                ('image','other.png','Preview',3,'Image',CAST(x'FF' AS TEXT));",
    );
    let mut rows = find(&repo, "Preview 发票");
    assert_eq!(rows.len(), 1);
    prepare_list_item(&mut rows[0], std::path::Path::new(""));
    assert!(rows[0].ocr_match && rows[0].ocr_text.is_none());
    let hit = rows[0].match_excerpt.as_ref().unwrap();
    assert_eq!(hit.source, "ocr");
    assert_eq!(hit.text, "订单号 20261225\n发票已寄出");
    let rows = find(&repo, "Preview");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.match_excerpt.is_none()));
}

#[test]
fn session_html_only_uses_the_same_plain_text_that_search_matched() {
    let repo = search_repository("");
    let entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
        "id": -1, "content_type": "rich_text", "content": "", "preview": "",
        "html_content": "<p>会议记录</p><p>发票已寄出</p>",
        "source_app": "Notes", "timestamp": 1, "is_pinned": false
    }))
    .unwrap();
    let rows = repo
        .search_page(Some("发票"), 1, 0, false, false, None, vec![&entry], None)
        .unwrap();
    assert_eq!(rows.len(), 1);
    let hit = rows[0].match_excerpt.as_ref().unwrap();
    assert!(hit.text.contains("发票已寄出"));
    assert!(!hit.text.contains("<p>"));
}

#[test]
fn metadata_file_and_dedicated_tag_or_note_search_get_no_excerpts() {
    let repo = search_repository(
        r#"INSERT INTO clipboard_history(content_type, content, source_app, timestamp, preview, note, tags)
         VALUES ('text', printf('%03000d', 1), 'Source',1,'preview','remark','["label"]'),
                ('file','/tmp/filename.csv','Finder',2,'filename.csv','','[]'),
                ('video','/tmp/filename.mov','Finder',3,'filename.mov','','[]');"#,
    );
    for term in ["Source", "remark", "label", "filename"] {
        let rows = find(&repo, term);
        assert!(!rows.is_empty() && rows.iter().all(|row| row.match_excerpt.is_none()));
    }
    repo.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE clipboard_history SET content=content||'remark label' WHERE timestamp=1",
            [],
        )
        .unwrap();
    for (term, tag, note) in [("label", true, false), ("remark", false, true)] {
        assert!(repo.search_filtered(term, 1, tag, note, None).unwrap()[0]
            .match_excerpt
            .is_none());
    }
}

#[test]
#[cfg(not(feature = "portable"))]
fn decrypted_content_uses_storage_bytes_and_remains_out_of_the_index() {
    let repo = search_repository("");
    let body = format!("开头\0{}发票", "段落".repeat(1200));
    let stored = encryption::encrypt_for_storage(&body).unwrap();
    add(&repo, 1, "rich_text", &stored, "摘要");
    add(&repo, 2, "text", "enc1:unreadable", "发票");
    while fill_batch(&repo.conn.lock().unwrap()).unwrap() != 0 {}
    let rows = find(&repo, "发票");
    assert_eq!(rows.len(), 1);
    assert!(rows[0]
        .match_excerpt
        .as_ref()
        .unwrap()
        .text
        .ends_with("发票"));
    let conn = repo.conn.lock().unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM history_trigrams", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row(
            "SELECT content FROM clipboard_history WHERE id=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        stored
    );
    drop(conn);

    // 临时记录用掉的额度只够放下解密后的正文，存储的密文会超过上限。
    let mut session = repo.get_entry_by_id(1).unwrap().unwrap();
    session.id = -1;
    session.sort_at = 3;
    session.content = format!(
        "{}发票",
        "x".repeat(32 * 1024 * 1024 - body.len() - "发票".len())
    );
    let page = repo
        .search_page(Some("发票"), 2, 0, false, false, None, vec![&session], None)
        .unwrap();
    assert_eq!(page.len(), 2);
    assert!(page[0].match_excerpt.is_some());
    assert!(page[1].match_excerpt.is_none());
}

#[test]
fn budget_stops_at_the_first_overflow_and_starts_again_on_the_next_page() {
    let repo = search_repository("");
    let long = format!("{}发票", "x".repeat(16 * 1024 * 1024));
    add(&repo, 3, "text", &long, "summary");
    add(&repo, 2, "text", &long, "summary");
    add(&repo, 1, "text", &format!("{}发票", "x".repeat(2001)), "");
    let rows = find(&repo, "发票");
    assert_eq!(rows.len(), 3);
    assert!(rows[0].match_excerpt.is_some());
    assert!(rows[1..].iter().all(|row| row.match_excerpt.is_none()));
    let next = repo
        .search_page(Some("发票"), 2, 1, false, false, None, vec![], None)
        .unwrap();
    assert_eq!(next.len(), 2);
    assert!(next.iter().all(|row| row.match_excerpt.is_some()));
}
