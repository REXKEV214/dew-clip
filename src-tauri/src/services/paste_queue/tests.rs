use super::*;

fn item(id: i64, text: &str) -> ClipboardEntry {
    serde_json::from_value(serde_json::json!({
        "id": id, "created_at": id, "content_type": "text", "content": text,
        "source_app": "Notes", "timestamp": id, "preview": text, "is_pinned": false
    }))
    .unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn selection_after_a_dewclip_paste_does_not_restart_the_queue() {
    use crate::services::clipboard_listener::selection::{Change, Content, ObservedCopy, SelectionFilter};
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        ..Default::default()
    };
    let copied = Instant::now();
    let pasted = copied + Duration::from_secs(1);
    queue.collect(&item(1, "姓名"), copied);
    queue.collect(&item(2, "地址"), copied);
    queue.consume_head(Some(pasted));
    let before = serde_json::to_value(queue.snapshot()).unwrap();
    let text = |value: &str| Content::fingerprint(None, Some(value), None, None, None);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("姓名")));
    for (elapsed, age, delta, entry) in [
        (40, 40, 1, item(3, "划词")),
        (70, 70, 1, item(1, "姓名")),
        (1070, 70, 2, item(1, "姓名")),
        (2040, 40, 1, item(1, "姓名")),
        (2070, 70, 1, item(1, "姓名")),
    ] {
        let at = pasted + Duration::from_millis(elapsed);
        let change = Change::Copy(ObservedCopy {
            content: text(&entry.content),
            captured_at: at,
            since_mouse_up: Some(Duration::from_millis(age)),
            change_count_delta: delta,
            payload: (entry, at),
        });
        for (capture, captured_at) in filter.observe(change) {
            queue.collect(&capture, captured_at);
        }
    }
    if let Some((capture, at)) = filter.flush_due(pasted + Duration::from_secs(3)) {
        queue.collect(&capture, at);
    }
    assert_eq!(serde_json::to_value(queue.snapshot()).unwrap(), before);
    assert_eq!(queue.last_paste_at, Some(pasted));
}

#[test]
fn an_unconfirmed_foreground_target_leaves_the_same_item_queued_for_retry() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::OneShot,
        ..Default::default()
    };
    let first = item(1, "First");
    let source = EntryIdentity::from_entry(&first);
    queue.push(&first);
    queue.push(&item(2, "Next"));
    let first_queue_id = queue.items[0].queue_id;
    let result = tauri::async_runtime::block_on(clipboard_ops::paste_to_target_and_then(
        PasteTarget::ForegroundApp(0), 0, PasteMode::Sequential,
        async {
            queue.finish_step(source, Some(Instant::now()), false, None);
            Ok(())
        },
    ));
    assert!(matches!(result, Err(AppError::Validation(reason)) if reason == "paste_target_unavailable"));
    assert_eq!(queue.items[0].queue_id, first_queue_id);
    assert_eq!(queue.items.len(), 2);
    assert_eq!(queue.pasted_in_round, 0);
    assert!(queue.last_paste_at.is_none());
}

#[test]
fn a_copy_after_a_paste_replaces_the_remaining_round() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        ..Default::default()
    };
    let copied = Instant::now();
    for entry in [item(1, "Name"), item(2, "Address"), item(3, "Email")] {
        assert!(!queue.collect(&entry, copied));
    }
    let pasted = copied + Duration::from_secs(1);
    queue.consume_head(Some(pasted));
    assert_eq!(queue.pasted_in_round, 1);
    assert_eq!(queue.round_total, 3);

    assert!(!queue.collect(&item(4, "City"), copied));
    assert_eq!(queue.items.len(), 3);
    assert!(queue.collect(&item(5, "Next name"), pasted + Duration::from_millis(1)));
    assert_eq!(
        queue
            .items
            .iter()
            .map(|item| item.identity.id)
            .collect::<Vec<_>>(),
        [5]
    );
    assert_eq!(queue.pasted_in_round, 0);
    assert_eq!(queue.round_total, 1);
}

#[test]
fn a_one_shot_ends_with_its_last_item_while_recording_stays_active() {
    for kind in [
        SequentialSessionKind::OneShot,
        SequentialSessionKind::Recording,
    ] {
        let mut queue = PasteQueueState {
            kind,
            ..Default::default()
        };
        assert!(!queue.has_items());
        queue.push(&item(1, "First field"));
        assert!(queue.has_items());
        queue.consume_head(Some(Instant::now()));
        queue.end_if_finished();
        assert!(!queue.has_items());
        assert_eq!(
            queue.kind,
            if kind == SequentialSessionKind::OneShot {
                SequentialSessionKind::Inactive
            } else {
                kind
            }
        );
    }
}

#[test]
fn a_skip_consumes_only_the_missing_item_without_counting_a_paste() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        ..Default::default()
    };
    let deleted = item(1, "Deleted");
    queue.push(&deleted);
    queue.push(&item(2, "Still queued"));
    let notice = queue.finish_step(
        EntryIdentity::from_entry(&deleted),
        None,
        false,
        Some("Alt+V".into()),
    );
    assert!(
        matches!(notice, SequentialNotice::Skipped { remaining: 1, hotkey: Some(key), round_ended: false } if key == "Alt+V")
    );
    assert_eq!(queue.items.front().unwrap().identity.id, 2);
    assert_eq!(queue.round_total, 1);
    assert_eq!(queue.pasted_in_round, 0);
    assert!(queue.last_paste_at.is_none());
}

#[test]
fn skipping_the_last_item_drops_the_retry_and_reports_whether_the_session_ends() {
    let deleted = item(1, "Deleted");
    for (kind, ends) in [
        (SequentialSessionKind::OneShot, true),
        (SequentialSessionKind::Recording, false),
    ] {
        let mut queue = PasteQueueState {
            kind,
            ..Default::default()
        };
        queue.push(&deleted);
        let notice = queue.finish_step(
            EntryIdentity::from_entry(&deleted),
            None,
            false,
            Some("Alt+V".into()),
        );
        assert!(
            matches!(notice, SequentialNotice::Skipped { remaining: 0, hotkey: None, round_ended } if round_ended == ends)
        );
        queue.end_if_finished();
        assert!(!queue.has_items());
        assert_eq!(queue.kind == SequentialSessionKind::Inactive, ends);
    }
}

#[test]
fn a_skip_without_a_registered_shortcut_only_reports_the_remaining_count() {
    let deleted = item(1, "Deleted");
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        ..Default::default()
    };
    queue.push(&deleted);
    queue.push(&item(2, "Still queued"));
    let notice = queue.finish_step(EntryIdentity::from_entry(&deleted), None, false, None);
    assert!(matches!(
        notice,
        SequentialNotice::Skipped {
            remaining: 1,
            hotkey: None,
            round_ended: false
        }
    ));
}

#[test]
fn the_progress_notice_reflects_whether_the_pasted_duplicate_was_deleted() {
    let repeated = item(1, "Repeated");
    let identity = EntryIdentity::from_entry(&repeated);
    for deleted in [true, false] {
        let mut queue = PasteQueueState {
            kind: SequentialSessionKind::OneShot,
            ..Default::default()
        };
        queue.push(&repeated);
        queue.push(&repeated);
        let notice = queue.finish_step(identity, Some(Instant::now()), deleted, None);
        if deleted {
            assert!(matches!(notice, SequentialNotice::Done { total: 1 }));
            assert!(queue.items.is_empty());
            queue.end_if_finished();
            assert_eq!(queue.kind, SequentialSessionKind::Inactive);
        } else {
            assert!(matches!(
                notice,
                SequentialNotice::Pasted {
                    current: 1,
                    total: 2
                }
            ));
            assert_eq!(queue.items.front().unwrap().identity, identity);
        }
    }
}

#[test]
fn deleting_history_removes_all_occurrences_of_that_exact_capture() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::OneShot,
        ..Default::default()
    };
    let deleted = item(8, "Original");
    let mut reused_id = item(8, "New row");
    reused_id.created_at += 10;
    for entry in [&deleted, &reused_id, &deleted] {
        queue.push(entry);
    }
    assert!(queue.remove_where(|item| item.identity.matches(&deleted)));
    assert_eq!(queue.items.len(), 1);
    assert!(queue.items[0].identity.matches(&reused_id));
    assert_eq!(queue.round_total, 1);
    assert!(queue.remove_where(|item| item.identity.matches(&reused_id)));
    queue.end_if_finished();
    assert_eq!(queue.kind, SequentialSessionKind::Inactive);
    assert!(!queue.has_items());
}

#[test]
fn reordering_distinguishes_multiple_occurrences_and_rejects_stale_orders() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        ..Default::default()
    };
    let repeated = item(1, "Repeated field");
    queue.push(&repeated);
    queue.push(&repeated);
    let first = queue.items[0].queue_id;
    let second = queue.items[1].queue_id;
    assert!(queue.reorder(&[second, first]));
    assert!(!queue.reorder(&[first, first]));
    assert_eq!(queue.items[0].queue_id, second);
    assert_eq!(queue.items[1].queue_id, first);
}

#[test]
fn an_empty_recording_ends_at_the_wall_clock_deadline_only_for_the_current_timer() {
    let mut queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        idle_generation: 2,
        idle_deadline_ms: Some(1_000 + IDLE_TIMEOUT_MS),
        ..Default::default()
    };
    assert!(queue
        .expire_if_idle(Some(1), 1_000 + IDLE_TIMEOUT_MS)
        .is_none());
    assert!(queue
        .expire_if_idle(Some(2), 999 + IDLE_TIMEOUT_MS)
        .is_none());
    assert!(queue
        .expire_if_idle(Some(2), 1_000 + IDLE_TIMEOUT_MS)
        .is_some());
    assert_eq!(queue.kind, SequentialSessionKind::Inactive);
}

#[test]
fn idle_checks_wait_at_most_thirty_seconds_and_follow_wall_clock_time() {
    let deadline = IDLE_TIMEOUT_MS;
    let queue = PasteQueueState {
        kind: SequentialSessionKind::Recording,
        idle_generation: 2,
        idle_deadline_ms: Some(deadline),
        ..Default::default()
    };
    assert_eq!(queue.idle_check_delay(2, 0), Some(Duration::from_secs(30)));
    assert_eq!(
        queue.idle_check_delay(2, deadline - 4_000),
        Some(Duration::from_secs(4))
    );
    assert_eq!(
        queue.idle_check_delay(2, deadline + 1_000),
        Some(Duration::ZERO)
    );
    assert_eq!(queue.idle_check_delay(1, deadline), None);
}
