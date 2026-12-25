use super::*;
use crate::domain::models::EntryIdentity;
use crate::infrastructure::repository::clipboard_repo::deletion::{
    delete_history, expire_deletions, undo_deletion,
};
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, PasteHistoryChange};
use crate::infrastructure::repository::migrations::migrate_storage;
use std::sync::{Arc, Mutex};

const DAY: i64 = 86_400_000;
const START: i64 = DAY * 20_000;
const NOTES: &str = "/Applications/Notes.app";

fn repository() -> SqliteClipboardRepository {
    let db = crate::database::init_db(":memory:").unwrap();
    SqliteClipboardRepository::new(Arc::new(Mutex::new(db)))
}

fn text(content: &str, app: &str, created: i64) -> ClipboardEntry {
    serde_json::from_value(serde_json::json!({
        "id": 0, "content_type": "text", "content": content, "preview": content,
        "source_app": app, "timestamp": created, "created_at": created,
        "sort_at": created, "is_pinned": false
    }))
    .unwrap()
}

fn capture(repo: &SqliteClipboardRepository, entry: &mut ClipboardEntry, time: i64) {
    entry.sort_at = time;
    entry.timestamp = time;
    entry.id = repo
        .save_with_conn(&repo.conn.lock().unwrap(), entry, None, None)
        .unwrap();
}

fn source(key: &str) -> HistoryFilter {
    HistoryFilter {
        source_key: Some(key.into()),
        ..Default::default()
    }
}

fn day(start: i64) -> HistoryFilter {
    HistoryFilter {
        from: Some(start),
        to: Some(start + DAY),
        ..Default::default()
    }
}

fn first_day(start: i64, app: Option<&str>) -> HistoryFilter {
    HistoryFilter {
        source_key: app.map(str::to_owned),
        date_field: DateField::First,
        ..day(start)
    }
}

fn page(repo: &SqliteClipboardRepository, filter: &HistoryFilter) -> Vec<ClipboardEntry> {
    repo.search_page(None, 80, 0, false, false, None, vec![], Some(filter))
        .unwrap()
}

fn copies(repo: &SqliteClipboardRepository) -> usize {
    repo.conn
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM history_copies", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn copies_merge_by_quarter_hour_preserve_first_and_match_both_conditions_together() {
    let repo = repository();
    let mut entry = text("daily log", "Notes", START);
    entry.source_app_path = Some(format!("{NOTES}/"));
    capture(&repo, &mut entry, START);
    entry.source_app = "微信".into();
    entry.source_app_path = None;
    capture(&repo, &mut entry, START + 1);
    entry.source_app = "备忘录".into();
    entry.source_app_path = Some(NOTES.into());
    capture(&repo, &mut entry, START + 2);
    capture(&repo, &mut entry, START + DAY);
    entry.source_app = "Safari".into();
    entry.source_app_path = Some("/Applications/Safari.app".into());
    capture(&repo, &mut entry, START + DAY * 2);
    assert_eq!(copies(&repo), 4);
    let sources = repo.history_sources([].into_iter()).unwrap();
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0].source_app, "Safari");
    assert_eq!(sources[1].source_app, "备忘录");
    assert_eq!(sources[1].source_app_path.as_deref(), Some(NOTES));
    assert_eq!(sources[1].count, 1);
    assert_eq!(sources[2].source_key, "微信");

    for (time, app, count) in [
        (START, NOTES, 1),
        (START + DAY, NOTES, 1),
        (START + DAY, "微信", 0),
        (START + DAY * 2, "/Applications/Safari.app", 1),
    ] {
        let filter = HistoryFilter {
            source_key: Some(app.into()),
            ..day(time)
        };
        assert_eq!(page(&repo, &filter).len(), count);
    }
    let mut first = HistoryFilter {
        date_field: DateField::First,
        ..day(START)
    };
    first.source_key = Some("微信".into());
    assert!(page(&repo, &first).is_empty());
    first.source_key = Some(NOTES.into());
    let row = page(&repo, &first).remove(0);
    assert_eq!(row.matched_copy.unwrap().copied_at, Some(START));
    let row = page(&repo, &day(START)).remove(0);
    assert_eq!(row.matched_copy.unwrap().copied_at, Some(START + 2));
    let row = page(&repo, &source(NOTES)).remove(0);
    assert_eq!(row.source_app, "Safari");
    assert_eq!(row.timestamp, START + DAY * 2);
    let hit = row.matched_copy.unwrap();
    assert_eq!(hit.copied_at, Some(START + DAY));
    assert_eq!(hit.source_app, "备忘录");
    assert_eq!(hit.source_app_path.as_deref(), Some(NOTES));
    assert!(page(
        &repo,
        &HistoryFilter {
            date_field: DateField::First,
            ..day(START + DAY)
        }
    )
    .is_empty());
}

#[test]
fn first_date_orders_by_the_exact_first_time_within_a_quarter_hour() {
    let repo = repository();
    let ten = START + 10 * 3_600_000;
    let minute = 60_000;
    let mut address = text("address", "Notes", ten + minute);
    let mut name = text("name", "Notes", ten + 8 * minute);
    capture(&repo, &mut address, ten + minute);
    capture(&repo, &mut name, ten + 8 * minute);
    capture(&repo, &mut address, ten + 14 * minute);
    let ordered = |filter| page(&repo, &filter).into_iter()
        .map(|row| (row.id, row.matched_copy.unwrap().copied_at.unwrap()))
        .collect::<Vec<_>>();
    let expected = [(name.id, ten + 8 * minute), (address.id, ten + minute)];
    assert_eq!(ordered(first_day(START, None)), expected);
    assert_eq!(ordered(first_day(START, Some("Notes"))), expected);
    assert_eq!(ordered(day(START)), [(address.id, ten + 14 * minute), (name.id, ten + 8 * minute)]);
    address.source_app = "Safari".into();
    capture(&repo, &mut address, ten + 14 * minute + 1);
    assert_eq!(ordered(first_day(START, None)), expected);
    assert!(ordered(first_day(START, Some("Safari"))).is_empty());
    assert_eq!(ordered(source("Safari")).len(), 1);
}

#[test]
fn pinned_search_and_paging_use_matching_times_even_after_a_later_copy_or_paste() {
    let repo = repository();
    let mut first = text("needle a", "微信", START);
    capture(&repo, &mut first, START);
    let mut second = text("needle b", "微信", START + 1000);
    capture(&repo, &mut second, START + 1000);
    first.source_app = "Safari".into();
    capture(&repo, &mut first, START + DAY);
    let mut unrelated = text("needle other", "Other", START + DAY);
    capture(&repo, &mut unrelated, START + DAY);
    let key = EntryIdentity::from_entry(&first);
    let filter = source("微信");
    let ids = |query, kind| {
        (0..3)
            .flat_map(|offset| {
                repo.search_page(query, 1, offset, false, false, kind, vec![], Some(&filter))
                    .unwrap()
            })
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(None, None), [second.id, first.id]);
    assert_eq!(ids(Some("needle"), Some("text")), [second.id, first.id]);
    assert!(ids(Some("needle"), Some("image")).is_empty());
    while crate::infrastructure::repository::history_search_index::fill_batch(
        &repo.conn.lock().unwrap(),
    )
    .unwrap()
        != 0
    {}
    assert_eq!(ids(Some("needle"), None), [second.id, first.id]);
    repo.set_pin_if_current(key, true).unwrap();
    assert_eq!(ids(Some("needle"), None), [first.id, second.id]);
    repo.set_pin_if_current(key, false).unwrap();
    assert_eq!(
        repo.apply_paste_history(key, false, true, None).unwrap(),
        Some(PasteHistoryChange::MovedToTop)
    );
    repo.record_use_if_current(key).unwrap();
    assert_eq!(ids(None, None), [second.id, first.id]);
    assert_eq!(copies(&repo), 4);
    assert_eq!(
        repo.apply_paste_history(key, true, true, None).unwrap(),
        Some(PasteHistoryChange::Deleted)
    );
    assert_eq!(ids(Some("needle"), None), [second.id]);
    assert_eq!(copies(&repo), 2);
    assert!(page(&repo, &source("Safari")).is_empty());
}

#[test]
fn filtering_after_new_copies_reorders_only_matching_entries_and_keeps_pages_distinct() {
    let repo = repository();
    let filter = HistoryFilter {
        source_key: Some("Notes".into()),
        ..day(START)
    };
    let read = |offset, limit| {
        repo.search_page(
            None,
            limit,
            offset,
            false,
            false,
            None,
            vec![],
            Some(&filter),
        )
        .unwrap()
        .into_iter()
        .map(|entry| entry.content)
        .collect::<Vec<_>>()
    };
    let mut oldest = text("oldest", "Notes", START);
    capture(&repo, &mut oldest, START);
    capture(&repo, &mut text("middle", "Notes", START + 1), START + 1);
    assert_eq!(read(0, 1), ["middle"]);
    capture(
        &repo,
        &mut text("elsewhere", "Safari", START + 2),
        START + 2,
    );
    assert_eq!(read(1, 1), ["oldest"]);
    capture(&repo, &mut text("newest", "Notes", START + 3), START + 3);
    assert_eq!(read(0, 2), ["newest", "middle"]);
    assert_eq!(read(2, 1), ["oldest"]);
    capture(&repo, &mut oldest, START + 900_000);
    capture(&repo, &mut oldest, START + DAY);
    assert_eq!(read(0, 5), ["oldest", "newest", "middle"]);
    let first = HistoryFilter {
        date_field: DateField::First,
        ..filter
    };
    let first_order = page(&repo, &first)
        .into_iter()
        .map(|entry| entry.content)
        .collect::<Vec<_>>();
    assert_eq!(first_order, ["newest", "middle", "oldest"]);
}

#[test]
fn same_time_different_sources_have_one_winner_and_unreadable_content_is_not_listed() {
    let repo = repository();
    let mut item = text("multiple sources", "Notes", START);
    capture(&repo, &mut item, START);
    item.source_app = "Safari".into();
    capture(&repo, &mut item, START);
    let mut hidden = text("private", "Mail", START + 1);
    capture(&repo, &mut hidden, START + 1);
    repo.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE clipboard_history SET content='enc1:unreadable' WHERE id=?1",
            [hidden.id],
        )
        .unwrap();
    assert_eq!(repo.history_sources([].into_iter()).unwrap().len(), 2);
    for pinned in [false, true] {
        if pinned {
            repo.set_pin_if_current(EntryIdentity::from_entry(&item), true)
                .unwrap();
        }
        let rows = page(&repo, &day(START));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].matched_copy.as_ref().unwrap().source_app, "Safari");
        assert!(page(&repo, &source("Mail")).is_empty());
    }
}

#[test]
fn searched_copies_keep_the_matched_source_date_and_session_excerpt_on_the_same_page() {
    let repo = repository();
    let body = format!("{}发票由财务统一寄出", "会议记录".repeat(650));
    let mut entry = text(&body, "备忘录", START);
    entry.preview = "会议记录".into();
    entry.source_app_path = Some(NOTES.into());
    capture(&repo, &mut entry, START);
    let mut session = entry.clone();
    session.id = -1;
    session.content_type = "rich_text".into();
    session.content = format!("{}临时发票", "临时".repeat(1100));
    session.session_copied_at = Some(START + 100);
    let mut image = session.clone();
    image.id = -2;
    image.content = "img.png".into();
    image.content_type = "image".into();
    image.ocr_text = Some("发票已寄出".into());
    image.session_copied_at = Some(START + 200);
    entry.source_app = "Safari".into();
    entry.source_app_path = None;
    capture(&repo, &mut entry, START + DAY);
    let filter = HistoryFilter { source_key: Some(NOTES.into()), ..day(START) };
    let rows = repo.search_page(Some("发票"), 3, 0, false, false, None,
        vec![&session, &image], Some(&filter)).unwrap();
    assert_eq!(rows.len(), 3);
    for (row, (time, source, suffix)) in rows.iter().zip([
        (START + 200, "ocr", "发票已寄出"),
        (START + 100, "content", "临时发票"),
        (START, "content", "发票由财务统一寄出"),
    ]) {
        let copy = row.matched_copy.as_ref().unwrap();
        assert_eq!(copy.copied_at, Some(time));
        assert_eq!(copy.source_app, "备忘录");
        let hit = row.match_excerpt.as_ref().unwrap();
        assert_eq!(hit.source, source);
        assert!(hit.text.ends_with(suffix));
    }
    assert_eq!(rows[2].source_app, "Safari");
    assert!(session.match_excerpt.is_none() && image.match_excerpt.is_none());
}

#[test]
fn filtered_and_plain_pages_preserve_embedded_nuls_and_limit_long_unicode_by_character() {
    let repo = repository();
    let body = "中📝".repeat(1800);
    let with_nul = format!("开头\0{body}");
    capture(&repo, &mut text(&body, "Notes", START), START);
    capture(&repo, &mut text(&with_nul, "Notes", START + 1), START + 1);
    for rows in [
        page(&repo, &source("Notes")),
        repo.get_history(80, 0, None).unwrap(),
        repo.search_filtered("Notes", 80, false, false, None)
            .unwrap(),
    ] {
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, with_nul);
        assert_eq!(rows[1].content, body.chars().take(2001).collect::<String>());
    }
}

#[test]
fn session_copies_merge_before_paging_and_keep_capture_times_when_used() {
    let repo = repository();
    let mut stored = text("shared", "Notes", START + DAY);
    capture(&repo, &mut stored, START + DAY);
    let mut temp = text("shared text", "Notes", START);
    temp.id = -1;
    temp.session_copied_at = Some(START + DAY * 2);
    temp.timestamp = START + DAY * 3;
    let rows = |filter: &HistoryFilter, offset| {
        repo.search_page(
            Some("shared"),
            1,
            offset,
            false,
            false,
            None,
            vec![&temp],
            Some(filter),
        )
        .unwrap()
    };
    let sources = repo.history_sources([&temp].into_iter()).unwrap();
    assert_eq!(sources[0].count, 2);
    assert_eq!(sources[0].copied_at, temp.session_copied_at);
    assert_eq!(rows(&source("Notes"), 0)[0].id, -1);
    assert_eq!(rows(&source("Notes"), 1)[0].id, stored.id);
    assert_eq!(rows(&day(START), 0)[0].id, -1);
    assert_eq!(rows(&day(START + DAY * 2), 0)[0].id, -1);
    assert!(rows(&day(START + DAY * 3), 0).is_empty());
    assert_eq!(
        rows(
            &HistoryFilter {
                date_field: DateField::First,
                ..day(START)
            },
            0
        )[0]
        .id,
        -1
    );
    assert!(rows(&source("Safari"), 0).is_empty());
    assert_eq!(copies(&repo), 1);
}

#[test]
fn legacy_rows_separate_known_inferred_and_unknown_times_and_survive_repeated_open() {
    let repo = repository();
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute_batch(
            "DROP TABLE history_copies;
             INSERT INTO clipboard_history (id,content_type,content,preview,source_app,timestamp,created_at,sort_at,
                                            use_count,last_used_at,is_pinned,is_external)
             VALUES (1,'text','a','a','Single',10,10,20,0,0,0,0),
                    (2,'text','b','b','Repeated',10,10,20,1,0,0,0),
                    (3,'text','c','c','Pasted',10,10,20,1,15,0,0),
                    (4,'text','d','d','Pinned',10,10,20,2,0,1,0),
                    (5,'file','e','e','External',10,10,20,1,0,0,1),
                    (6,'text','f','f','Unknown',10,10,20,0,0,0,0);",
        ).unwrap();
        for _ in 0..2 {
            migrate_storage(&conn).unwrap();
        }
    }
    assert_eq!(copies(&repo), 10);
    let first = page(&repo, &first_day(0, None));
    assert_eq!(first.len(), 6);
    for row in first {
        let hit = row.matched_copy.unwrap();
        assert_eq!(hit.copied_at, Some(10));
        assert_eq!(hit.source_app, if row.id == 1 { "Single" } else { "" });
    }
    assert!(page(&repo, &first_day(0, Some("Repeated"))).is_empty());
    let filter = |app: &str, start| HistoryFilter {
        source_key: Some(app.into()),
        from: Some(start),
        to: Some(start + 1),
        ..Default::default()
    };
    assert_eq!(page(&repo, &filter("Single", 10)).len(), 1);
    assert!(page(&repo, &filter("Single", 20)).is_empty());
    assert_eq!(page(&repo, &filter("Repeated", 20)).len(), 1);
    assert!(page(&repo, &filter("Repeated", 10)).is_empty());
    for app in ["Pasted", "Pinned", "External"] {
        assert!(page(&repo, &source(app))[0]
            .matched_copy
            .as_ref()
            .unwrap()
            .copied_at
            .is_none());
        assert!(page(&repo, &filter(app, 10)).is_empty());
        assert!(page(&repo, &filter(app, 20)).is_empty());
        assert!(page(
            &repo,
            &HistoryFilter {
                date_field: DateField::First,
                ..filter(app, 10)
            }
        )
        .is_empty());
    }
    assert_eq!(
        page(
            &repo,
            &HistoryFilter {
                to: Some(11),
                ..Default::default()
            }
        )
        .len(),
        6
    );
    assert_eq!(repo.history_sources([].into_iter()).unwrap().len(), 5);
    let mut recent = text("new copy", "Pasted", 15);
    capture(&repo, &mut recent, 15);
    let pasted = page(&repo, &source("Pasted"));
    assert_eq!(pasted[0].id, recent.id);
    assert_eq!(pasted[1].id, 3);
    assert_eq!(pasted[1].timestamp, 20);
    assert_eq!(pasted[1].created_at, 10);
}

#[test]
fn older_writer_reusing_an_id_or_changing_source_does_not_lose_known_copies() {
    let repo = repository();
    let mut item = text("persisted", "Old", START);
    capture(&repo, &mut item, START);
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute(
            "UPDATE clipboard_history SET source_app='New',use_count=1,sort_at=?1",
            [START + DAY],
        )
        .unwrap();
        migrate_storage(&conn).unwrap();
        migrate_storage(&conn).unwrap();
    }
    assert_eq!(copies(&repo), 2);
    assert_eq!(page(&repo, &source("New")).len(), 1);
    assert_eq!(page(&repo, &source("Old")).len(), 1);
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute_batch(
            "DELETE FROM clipboard_history;
             INSERT INTO clipboard_history(id,content_type,content,source_app,timestamp,created_at,sort_at,preview)
             VALUES(1,'text','other','Different',30,30,30,'other');",
        ).unwrap();
        assert!(conn
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM history_copies c JOIN clipboard_history h
          ON h.id=c.entry_id AND h.created_at=c.entry_created_at)",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap());
        migrate_storage(&conn).unwrap();
    }
    assert_eq!(copies(&repo), 1);
    assert!(page(&repo, &source("New")).is_empty());
    assert_eq!(page(&repo, &source("Different"))[0].id, item.id);
}

#[test]
fn undo_moves_copies_to_the_new_identity_and_expiry_only_deletes_its_own_copies() {
    let root = tempfile::tempdir().unwrap();
    for undo in [true, false] {
        let repo = repository();
        let mut session = Default::default();
        let mut old = text("old", "Editor", START);
        capture(&repo, &mut old, START);
        let pending = delete_history(&repo.conn.lock().unwrap(), &mut session, None)
            .unwrap()
            .unwrap()
            .pending;
        let mut new = text("different", "Browser", START + DAY);
        capture(&repo, &mut new, START + DAY);
        assert_eq!(old.id, new.id);
        migrate_storage(&repo.conn.lock().unwrap()).unwrap();
        assert_eq!(copies(&repo), 2);
        assert!(page(&repo, &source("Editor")).is_empty());
        assert_eq!(repo.history_sources([].into_iter()).unwrap().len(), 1);
        if undo {
            undo_deletion(
                &repo,
                &repo.conn.lock().unwrap(),
                &mut session,
                Some(pending.undo_id),
            )
            .unwrap();
            let restored = page(&repo, &source("Editor")).remove(0);
            assert_ne!(restored.id, old.id);
            assert_eq!(restored.created_at, old.created_at);
            assert_eq!(copies(&repo), 2);
        } else {
            expire_deletions(&repo.conn.lock().unwrap(), root.path(), pending.expires_at).unwrap();
            assert!(page(&repo, &source("Editor")).is_empty());
            assert_eq!(copies(&repo), 1);
        }
        assert_eq!(
            page(&repo, &source("Browser"))[0].created_at,
            new.created_at
        );
    }
}

#[test]
fn undo_combines_sources_and_keeps_only_the_earliest_first_time() {
    let repo = repository();
    let mut session = Default::default();
    let later = chrono::Utc::now().timestamp_millis() / 900_000 * 900_000 + DAY;
    let mut old = text("repeat", "Old", START);
    capture(&repo, &mut old, START);
    old.source_app = "Shared".into();
    capture(&repo, &mut old, later);
    let pending = delete_history(&repo.conn.lock().unwrap(), &mut session, None)
        .unwrap()
        .unwrap()
        .pending;
    let mut current = text("repeat", "Shared", later + 1);
    capture(&repo, &mut current, later + 1);
    undo_deletion(
        &repo,
        &repo.conn.lock().unwrap(),
        &mut session,
        Some(pending.undo_id),
    )
    .unwrap();
    assert_eq!(repo.get_count().unwrap(), 1);
    assert_eq!(copies(&repo), 2);
    let old_source = page(&repo, &source("Old")).remove(0);
    assert_eq!(old_source.created_at, current.created_at);
    assert_eq!(old_source.matched_copy.unwrap().copied_at, Some(START));
    assert_eq!(
        page(&repo, &source("Shared"))[0]
            .matched_copy
            .as_ref()
            .unwrap()
            .copied_at,
        Some(later + 1)
    );
    assert_eq!(page(&repo, &first_day(START, Some("Old"))).len(), 1);
    assert!(page(&repo, &first_day(later, None)).is_empty());
    assert!(page(&repo, &first_day(later, Some("Shared"))).is_empty());
}

#[test]
fn undo_preserves_the_original_day_and_app_after_recapture_and_reopen() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("clipboard.db");
    let open = || SqliteClipboardRepository::new(Arc::new(Mutex::new(
        crate::database::init_db(path.to_str().unwrap()).unwrap(),
    )));
    let repo = open();
    let mut session = Default::default();
    let friday = (chrono::Utc::now().timestamp_millis() / DAY + 1) * DAY;
    let monday = friday - 4 * DAY;
    capture(&repo, &mut text("invoice", "Notes", monday), monday);
    let pending = delete_history(&repo.conn.lock().unwrap(), &mut session, None).unwrap().unwrap();
    let mut current = text("invoice", "Safari", friday);
    capture(&repo, &mut current, friday);
    undo_deletion(&repo, &repo.conn.lock().unwrap(), &mut session, Some(pending.pending.undo_id)).unwrap();
    drop(repo);

    let reopened = open();
    let rows = page(&reopened, &first_day(monday, Some("Notes")));
    assert_eq!(rows.len(), 1);
    assert_eq!(EntryIdentity::from_entry(&rows[0]), EntryIdentity::from_entry(&current));
    assert_eq!(rows[0].source_app, "Safari");
    let hit = rows[0].matched_copy.as_ref().unwrap();
    assert_eq!(hit.source_app, "Notes");
    assert_eq!(hit.copied_at, Some(monday));
    assert!(page(&reopened, &first_day(monday, Some("Safari"))).is_empty());
    for app in [None, Some("Safari"), Some("Notes")] {
        assert!(page(&reopened, &first_day(friday, app)).is_empty());
    }
    assert_eq!(page(&reopened, &day(friday))[0].matched_copy.as_ref().unwrap().source_app, "Safari");
}

#[test]
fn undo_in_the_same_app_and_slot_keeps_first_and_latest_times_on_one_row() {
    let repo = repository();
    let mut session = Default::default();
    let start = (chrono::Utc::now().timestamp_millis() / DAY + 1) * DAY;
    let mut original = text("invoice", "Notes", start);
    capture(&repo, &mut original, start);
    capture(&repo, &mut original, start + 1000);
    delete_history(&repo.conn.lock().unwrap(), &mut session, None).unwrap().unwrap();
    let mut current = text("invoice", "Notes", start + 2000);
    capture(&repo, &mut current, start + 2000);
    undo_deletion(&repo, &repo.conn.lock().unwrap(), &mut session, None).unwrap();
    assert_eq!(copies(&repo), 1);
    let first = page(&repo, &first_day(start, Some("Notes")));
    assert_eq!(first[0].created_at, current.created_at);
    assert_eq!(first[0].matched_copy.as_ref().unwrap().copied_at, Some(start));
    assert_eq!(page(&repo, &day(start))[0].matched_copy.as_ref().unwrap().copied_at, Some(start + 2000));
}

#[test]
fn undo_of_saved_as_and_original_keeps_one_first_source_on_the_recaptured_entry() {
    let repo = repository();
    let mut session = Default::default();
    let start = (chrono::Utc::now().timestamp_millis() / DAY + 1) * DAY;
    for (app, time) in [("微信", start), ("Manual", start + 1)] {
        capture(&repo, &mut text("invoice", app, time), time);
    }
    let removed = delete_history(&repo.conn.lock().unwrap(), &mut session, None).unwrap().unwrap();
    assert_eq!(removed.pending.count, 2);
    let mut current = text("invoice", "Safari", start + 2);
    capture(&repo, &mut current, start + 2);
    undo_deletion(&repo, &repo.conn.lock().unwrap(), &mut session, None).unwrap();
    assert_eq!(repo.get_count().unwrap(), 1);
    assert_eq!(copies(&repo), 3);
    for app in ["微信", "Manual", "Safari"] {
        let rows = page(&repo, &source(app));
        assert_eq!(EntryIdentity::from_entry(&rows[0]), EntryIdentity::from_entry(&current));
        let first = page(&repo, &first_day(start, Some(app)));
        assert_eq!(first.len(), usize::from(app == "微信"));
    }
    let first = page(&repo, &first_day(start, None));
    assert_eq!(first.len(), 1);
    let hit = first[0].matched_copy.as_ref().unwrap();
    assert_eq!(hit.source_app, "微信");
    assert_eq!(hit.copied_at, Some(start));
}

#[test]
fn failed_copy_writes_rollback_capture_expiry_and_restore() {
    let root = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut session = Default::default();
    let mut old = text("same", "Original", START);
    capture(&repo, &mut old, START);
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TEMP TRIGGER reject_copy BEFORE INSERT ON history_copies
                            BEGIN SELECT RAISE(ABORT,'copy write failed'); END;",
        )
        .unwrap();
        let added = text("new", "New", START + 1);
        assert!(repo.save_with_conn(&conn, &added, None, None).is_err());
        old.source_app = "New".into();
        assert!(repo.save_with_conn(&conn, &old, None, None).is_err());
        conn.execute_batch("DROP TRIGGER reject_copy;").unwrap();
    }
    assert_eq!(repo.get_count().unwrap(), 1);
    let stored = repo.get_entry_by_id(old.id).unwrap().unwrap();
    assert_eq!(stored.source_app, "Original");
    assert_eq!(stored.use_count, 0);
    let pending = delete_history(&repo.conn.lock().unwrap(), &mut session, None)
        .unwrap()
        .unwrap()
        .pending;
    let mut new = text("new", "New", START + DAY);
    capture(&repo, &mut new, START + DAY);
    {
        let conn = repo.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TEMP TRIGGER reject_copy_delete BEFORE DELETE ON history_copies
                            BEGIN SELECT RAISE(ABORT,'copy deletion failed'); END;",
        )
        .unwrap();
        assert!(undo_deletion(&repo, &conn, &mut session, None).is_err());
        assert!(expire_deletions(&conn, root.path(), pending.expires_at).is_err());
        assert!(repo
            .prune_history_batch(&conn, root.path(), Some(START + DAY * 2), 10)
            .is_err());
        assert_eq!(
            conn.query_row("SELECT count(*) FROM deleted_history", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            1
        );
        conn.execute_batch("DROP TRIGGER reject_copy_delete;")
            .unwrap();
        undo_deletion(&repo, &conn, &mut session, None).unwrap();
    }
    assert_eq!(copies(&repo), 2);
    assert_eq!(page(&repo, &source("Original")).len(), 1);
    assert_eq!(page(&repo, &source("New")).len(), 1);
    repo.prune_history_batch(
        &repo.conn.lock().unwrap(),
        root.path(),
        Some(START + DAY),
        10,
    )
    .unwrap();
    assert_eq!(copies(&repo), 1);
    assert!(page(&repo, &source("Original")).is_empty());
}
