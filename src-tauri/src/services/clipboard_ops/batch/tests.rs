use super::*;
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, RwLock};

fn item(kind: &str, content: &str) -> BatchStep {
    BatchStep {
        content_type: kind.into(),
        content: content.into(),
    }
}

fn text(content: &str) -> BatchStep {
    BatchStep::text(content.into())
}

fn join(items: Vec<BatchStep>, connector: &str) -> Vec<BatchStep> {
    build_batch_steps(items.into_iter().map(Ok), connector).unwrap()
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
            resolve_batch_steps(&repo, &session, None, &sources, connector, None).unwrap(),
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
        resolve_batch_steps(&repo, &session, Some(dir.path()), sources, "\n", confirmed)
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
