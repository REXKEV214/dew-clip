use super::*;
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, RwLock};

fn item(kind: &str, content: &str) -> BatchStep {
    BatchStep {
        content_type: kind.into(),
        content: content.into(),
        html: None,
    }
}

fn text(content: &str) -> BatchStep {
    BatchStep::text(content.into())
}

fn join(items: Vec<BatchStep>, connector: &str) -> Vec<BatchStep> {
    build_batch_steps(items.into_iter().map(Ok), connector, None).unwrap()
}

#[test]
fn merges_text_and_connectors_into_one_plain_text_paste() {
    assert_eq!(
        join(vec![text("a"), text("b"), text("c")], "\n"),
        [text("a\nb\nc")]
    );
    assert_eq!(join(vec![text("a"), text("b")], "、"), [text("a、b")]);
    assert_eq!(
        join(
            vec![item("rich_text", "a"), item("code", "b"), item("url", "c")],
            " "
        ),
        [text("a b c")]
    );
}

#[test]
fn image_gets_its_own_step_between_text() {
    assert_eq!(
        join(vec![text("a"), item("image", "img"), text("b")], "\n"),
        [text("a\n"), item("image", "img"), text("\nb")]
    );
}

#[test]
fn keeps_the_connector_between_images_and_other_media() {
    assert_eq!(
        join(vec![item("image", "one"), item("image", "two")], "\n"),
        [item("image", "one"), text("\n"), item("image", "two")]
    );
    assert_eq!(
        join(vec![item("video", "movie"), item("file", "notes")], "，"),
        [item("video", "movie"), text("，"), item("file", "notes")]
    );
}

#[test]
fn empty_selection_has_no_steps() {
    assert!(join(Vec::new(), "\n").is_empty());
}

const PICTURE_HTML: &str = r#"<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==">"#;
const PICTURE: EntryIdentity = EntryIdentity { id: 1, created_at: 10 };
const WORD: EntryIdentity = EntryIdentity { id: 2, created_at: 20 };
const RICH: EntryIdentity = EntryIdentity { id: 3, created_at: 30 };

fn rich_entries() -> SqliteClipboardRepository {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history
            (id, created_at, timestamp, content_type, content, html_content, source_app, preview)
         VALUES (1, 10, 10, 'rich_text', '', ?1, 'Safari', 'picture'),
                (2, 20, 20, 'text', 'word', NULL, 'Notes', 'word'),
                (3, 30, 30, 'rich_text', 'bold', '<strong>bold</strong>', 'Safari', 'bold')",
        [PICTURE_HTML],
    ).unwrap();
    SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)))
}

#[test]
fn image_only_html_keeps_its_own_step_at_every_position() {
    let repo = rich_entries();
    let session = SessionHistory(RwLock::default());
    let picture = || BatchStep {
        html: Some(PICTURE_HTML.into()),
        ..item("rich_text", "")
    };
    for rule in [None, Some(PasteFormat::Original), Some(PasteFormat::Plain), Some(PasteFormat::Markdown)] {
        let steps = |sources: &[EntryIdentity]| {
            resolve_batch_steps(&repo, &session, None, sources, "\n", None, rule).unwrap()
        };
        assert_eq!(steps(&[PICTURE]), [picture()]);
        assert_eq!(steps(&[PICTURE, WORD]), [picture(), text("\nword")]);
        assert_eq!(steps(&[WORD, PICTURE, WORD]), [text("word\n"), picture(), text("\nword")]);
        assert_eq!(steps(&[WORD, PICTURE]), [text("word\n"), picture()]);
    }
}

#[test]
fn merged_copy_rejects_image_only_html_before_writing() {
    let repo = rich_entries();
    let session = SessionHistory(RwLock::default());
    for sources in [&[PICTURE][..], &[WORD, PICTURE], &[PICTURE, WORD]] {
        assert!(matches!(merged_text(&repo, &session, sources, "\n"),
            Err(AppError::Validation(code)) if code == "batch_copy_text_only"));
    }
}

#[test]
fn single_rich_text_uses_the_app_format_and_joined_text_stays_plain() {
    use PasteFormat::{Markdown, Original, Plain};
    let repo = rich_entries();
    let session = SessionHistory(RwLock::default());
    let rich = || read_batch_item(&repo, &session, &RICH).unwrap();
    let steps = |items: Vec<BatchStep>, rule| {
        build_batch_steps(items.into_iter().map(Ok), "、", rule).unwrap()
    };
    for rule in [None, Some(Plain), Some(Markdown), Some(Original)] {
        let expected = match rule {
            Some(Markdown) => text("**bold**"),
            Some(Original) => rich(),
            _ => text("bold"),
        };
        assert_eq!(steps(vec![rich()], rule), [expected]);
        assert_eq!(steps(vec![rich(), text("word")], rule), [text("bold、word")]);
        assert_eq!(steps(vec![text("word"), rich()], rule), [text("word、bold")]);
        assert_eq!(steps(vec![rich(), rich()], rule), [text("bold、bold")]);
    }
    let bounded = || vec![item("image", "photo"), rich(), item("file", "paper")];
    assert_eq!(steps(bounded(), Some(Markdown)),
        [item("image", "photo"), text("、**bold**、"), item("file", "paper")]);
    assert_eq!(steps(bounded(), Some(Original)),
        [item("image", "photo"), text("、"), rich(), text("、"), item("file", "paper")]);
    assert_eq!(steps(bounded(), None),
        [item("image", "photo"), text("、bold、"), item("file", "paper")]);
    assert_eq!(merged_text(&repo, &session, &[RICH], "、").unwrap(), "bold");
}

#[test]
fn failed_rich_text_write_skips_the_keystroke_and_keeps_every_source() {
    let repo = rich_entries();
    let session = SessionHistory(RwLock::default());
    let sources = [PICTURE, WORD];
    let steps = resolve_batch_steps(&repo, &session, None, &sources, "\n", None, None).unwrap();
    let result = tauri::async_runtime::block_on(run_batch_steps(
        &steps,
        async { Ok(()) },
        || true,
        |step| {
            assert_eq!(step.html.as_deref(), Some(PICTURE_HTML));
            Err(AppError::Internal("clipboard_write_failed".into()))
        },
        async || Ok(()),
        |_| panic!("写入失败时不能发送粘贴按键"),
    ));
    assert_eq!((result.sent, result.total), (0, 2));
    assert_eq!(result.stop_reason, Some("clipboard_write_failed"));
    assert!(result.completed_sources(&sources).is_empty());
}

#[test]
fn delete_after_paste_waits_for_the_image_only_html_step() {
    let repo = rich_entries();
    let session = SessionHistory(RwLock::default());
    let sources = [WORD, PICTURE];
    let steps = resolve_batch_steps(&repo, &session, None, &sources, "\n", None, None).unwrap();
    for target_still_active in [false, true] {
        let current = Cell::new(true);
        let result = tauri::async_runtime::block_on(run_batch_steps(
            &steps,
            async { Ok(()) },
            || current.get(),
            |step| {
                if step.content_type == "rich_text" {
                    current.set(target_still_active);
                }
                Ok(1)
            },
            async || Ok(()),
            |_| Ok(()),
        ));
        assert_eq!(result.sent, if target_still_active { 2 } else { 1 });
        for &source in result.completed_sources(&sources) {
            repo.apply_paste_history(source, true, false, None).unwrap();
        }
        for source in sources {
            assert_eq!(repo.get_entry_by_id(source.id).unwrap().is_none(), target_still_active);
        }
    }
}

#[test]
fn merged_copy_uses_batch_order_and_full_text_and_rejects_a_deleted_source() {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::database::init_db(dir.path().join("clipboard.db").to_str().unwrap()).unwrap();
    let long = "文章".repeat(4000);
    let insert = |id, kind, content: &str| {
        conn.execute("INSERT INTO clipboard_history(id, content_type, content, source_app, timestamp, created_at, preview)
                      VALUES (?1, ?2, ?3, 'Notes', ?1, ?1, '…')", rusqlite::params![id, kind, content]).unwrap();
        EntryIdentity { id, created_at: id }
    };
    let first = insert(1, "rich_text", &long);
    let second = insert(2, "code", "\t代码  ");
    let last = insert(3, "url", "https://example.org");
    let media = [insert(4, "image", "picture"), insert(5, "video", "movie"), insert(6, "file", "paper")];
    let conn = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(conn.clone());
    let session = SessionHistory(RwLock::default());
    let sources = [last, first, second];
    for connector in ["\n", " ", "、", "，", "。", "；"] {
        let output = merged_text(&repo, &session, &sources, connector).unwrap();
        assert_eq!(output, format!("https://example.org{connector}{long}{connector}\t代码  "));
        assert_eq!(
            resolve_batch_steps(&repo, &session, None, &sources, connector, None, None).unwrap(),
            [text(&output)]
        );
    }
    assert!(merged_text(&repo, &session, &[], "\n").is_err());
    for file in media {
        assert!(merged_text(&repo, &session, &[first, file], "\n").is_err());
    }
    conn.lock().unwrap().execute("DELETE FROM clipboard_history WHERE id = ?1", [first.id]).unwrap();
    assert!(matches!(merged_text(&repo, &session, &sources, "\n"),
        Err(AppError::Validation(code)) if code == "content_unavailable"));
}

#[test]
fn full_text_and_every_file_group_are_checked_in_order_before_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("clipboard.db");
    let conn = crate::database::init_db(db.to_str().unwrap()).unwrap();
    let paper = dir.path().join("paper.txt");
    std::fs::write(&paper, "notes").unwrap();
    let missing =
        ["lost.txt", "gone.txt"].map(|name| dir.path().join(name).to_string_lossy().into_owned());
    let long = "文章".repeat(4000);
    let insert = |id, kind, content: &str| {
        conn.execute("INSERT INTO clipboard_history(id, content_type, content, source_app, timestamp, created_at, preview)
                      VALUES (?1, ?2, ?3, 'Notes', ?1, ?1, '…')", rusqlite::params![id, kind, content]).unwrap();
        EntryIdentity { id, created_at: id }
    };
    let first = insert(1, "text", &long);
    let files = insert(2, "file", &format!("{}\n{}", missing[0], paper.display()));
    let other_files = insert(3, "file", &format!("{}\n{}", paper.display(), missing[1]));
    let last = insert(4, "code", "end");
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let session = SessionHistory(RwLock::default());
    let resolve = |sources: &[EntryIdentity], confirmed: Option<&[String]>| {
        resolve_batch_steps(&repo, &session, Some(dir.path()), sources, "\n", confirmed, None)
    };
    assert_eq!(
        resolve(&[last, first], None).unwrap(),
        [text(&format!("end\n{long}"))]
    );
    let reused = EntryIdentity {
        id: first.id,
        created_at: 55,
    };
    assert_eq!(
        resolve(&[last, reused], None).unwrap_err().to_string(),
        "[validation] content_unavailable"
    );
    let sources = [first, files, other_files];
    let error = resolve(&sources, None).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "[validation] files_partially_missing {}",
            serde_json::to_string(&missing).unwrap()
        )
    );
    assert!(resolve(&sources, Some(&missing[..1])).is_err());
    let kept = paper.to_str().unwrap();
    assert_eq!(
        resolve(&sources, Some(&missing)).unwrap(),
        [
            text(&format!("{long}\n")),
            item("file", kept),
            text("\n"),
            item("file", kept)
        ]
    );
    std::fs::remove_file(&paper).unwrap();
    assert_eq!(
        resolve(&sources, Some(&missing)).unwrap_err().to_string(),
        "[validation] file_missing"
    );
}

fn run_until_switch(switch_at_check: Option<usize>) -> (BatchPasteResult, Vec<&'static str>) {
    let events = RefCell::new(Vec::new());
    let checks = Cell::new(0);
    let writes = Cell::new(0);
    let result = tauri::async_runtime::block_on(run_batch_steps(
        &[text("start"), item("image", "picture"), text("end")],
        async {
            events.borrow_mut().push("handoff");
            Ok(())
        },
        || {
            events.borrow_mut().push("check");
            checks.set(checks.get() + 1);
            switch_at_check != Some(checks.get())
        },
        |_| {
            events.borrow_mut().push("write");
            writes.set(writes.get() + 1);
            Ok(writes.get())
        },
        async || {
            events.borrow_mut().push("wait");
            Ok(())
        },
        |change| {
            assert_eq!(change, writes.get());
            events.borrow_mut().push("send");
            Ok(())
        },
    ));
    (result, events.into_inner())
}

#[test]
fn batch_switch_before_next_step_stops_before_writing() {
    let (before_first, events) = run_until_switch(Some(1));
    assert_eq!(before_first.sent, 0);
    assert_eq!(events, ["handoff", "check"]);
    let (result, events) = run_until_switch(Some(3));
    assert_eq!(
        result,
        BatchPasteResult {
            sent: 1,
            total: 3,
            stop_reason: Some("paste_target_changed"),
            blocked_app: None,
        }
    );
    assert!(!result.completed());
    assert_eq!(
        events,
        ["handoff", "check", "write", "wait", "check", "send", "check"]
    );
}

#[test]
fn switching_during_the_modifier_wait_stops_before_the_key_and_keeps_history() {
    let (result, events) = run_until_switch(Some(6));
    assert_eq!(
        result,
        BatchPasteResult {
            sent: 2,
            total: 3,
            stop_reason: Some("paste_target_changed"),
            blocked_app: None,
        }
    );
    assert!(!result.completed());
    assert_eq!(
        events.iter().filter(|event| **event == "handoff").count(),
        1
    );
    assert_eq!(
        &events[events.len() - 4..],
        ["check", "write", "wait", "check"]
    );
}

#[test]
fn only_a_completed_batch_updates_history_and_hands_off_once() {
    let (result, events) = run_until_switch(None);
    assert!(result.completed());
    assert_eq!(result.sent, 3);
    assert_eq!(events[0], "handoff");
    for step in events[1..].chunks(5) {
        assert_eq!(step, ["check", "write", "wait", "check", "send"]);
    }
}

#[test]
fn revoked_permission_stops_a_batch_before_the_next_key_or_history_change() {
    use crate::services::clipboard_ops::{authorized_route, PasteRoute};
    let result = tauri::async_runtime::block_on(run_batch_steps(
        &[text("first"), text("second"), text("third")],
        async { authorized_route(PasteRoute::Target).map(|_| ()) },
        || true,
        |step| Ok(if step.content == "first" { 1 } else { 2 }),
        async || Ok(()),
        |change| {
            let route = if change == 1 { PasteRoute::Target } else { PasteRoute::CopyOnly };
            authorized_route(route).map(|_| ())
        },
    ));
    assert_eq!((result.sent, result.total), (1, 3));
    assert_eq!(result.stop_reason, Some("accessibility_permission_required"));
    assert!(!result.completed());
}

#[test]
fn a_new_copy_stops_before_the_next_key() {
    let result = tauri::async_runtime::block_on(run_batch_steps(
        &[text("first"), text("second")],
        async { Ok(()) },
        || true,
        |_| Ok(12),
        async || Ok(()),
        |_| {
            Err(AppError::Validation(
                "clipboard_changed_during_paste".into(),
            ))
        },
    ));
    assert_eq!(
        result,
        BatchPasteResult {
            sent: 0,
            total: 2,
            stop_reason: Some("clipboard_changed_during_paste"),
            blocked_app: None,
        }
    );
    assert!(!result.completed());
}
