use super::{
    delete_history, pending_deletion, undo_deletion, ClipboardEntry, ConfirmedEntry,
    PendingHistoryDeletion, RestoredHistory, SELECTION_CHANGED, UNDO_EXPIRED,
};
use crate::infrastructure::repository::clipboard_repo::deletion::{expire_deletions, next_expiry};
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, SqliteClipboardRepository};
use crate::infrastructure::repository::migrations::run_migrations;
use rusqlite::Connection;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Fixture {
    root: PathBuf,
    conn: Arc<Mutex<Connection>>,
    repo: SqliteClipboardRepository,
    session: VecDeque<ClipboardEntry>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("dewclip-batch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("attachments")).unwrap();
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let conn = Arc::new(Mutex::new(conn));
        Self {
            root,
            repo: SqliteClipboardRepository::new(conn.clone()),
            conn,
            session: VecDeque::new(),
        }
    }

    fn attachment(&self, name: &str) -> PathBuf {
        let path = self.root.join("attachments").join(name);
        std::fs::write(&path, b"attachment").unwrap();
        path
    }

    fn row(&self, id: Option<i64>, created_at: i64, image: Option<&Path>) -> i64 {
        let conn = self.conn.lock().unwrap();
        let (kind, content, external) = match image {
            Some(path) => ("image", path.to_string_lossy().into_owned(), 1),
            None => ("text", format!("text {created_at}"), 0),
        };
        conn.execute(
            "INSERT INTO clipboard_history
                     (id, content_type, content, source_app, timestamp, sort_at, created_at, preview, is_external)
                 VALUES (?1, ?2, ?3, 'Test', ?4, ?4, ?4, 'preview', ?5)",
            rusqlite::params![id, kind, content, created_at, external],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn session_entry(&mut self, id: i64, created_at: i64) {
        self.session.push_back(
            serde_json::from_value(serde_json::json!({
                "id": id, "content_type": "text", "content": "session", "source_app": "Test",
                "timestamp": created_at, "created_at": created_at, "sort_at": created_at,
                "preview": "session", "is_pinned": false,
            }))
            .unwrap(),
        );
    }

    fn ids(&self) -> Vec<i64> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id FROM clipboard_history ORDER BY id").unwrap();
        let ids = stmt.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        ids
    }

    fn delete(&mut self, items: &[ConfirmedEntry]) -> crate::error::AppResult<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(delete_history(&conn, &mut self.session, Some(items))?.map_or(0, |deleted| deleted.pending.count))
    }

    fn pending(&self) -> Option<PendingHistoryDeletion> {
        pending_deletion(&self.conn.lock().unwrap()).unwrap()
    }

    fn undo(&mut self, id: Option<i64>) -> crate::error::AppResult<RestoredHistory> {
        undo_deletion(&self.repo, &self.conn.lock().unwrap(), &mut self.session, id)
    }

    fn sweep(&self) {
        let conn = self.conn.lock().unwrap();
        self.repo
            .sweep_attachment_deletions(&conn, &self.root, Vec::new(), self.session.iter())
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn confirmed(id: i64, created_at: i64) -> ConfirmedEntry {
    ConfirmedEntry { id, created_at, is_pinned: false }
}

#[test]
fn a_failing_row_keeps_the_whole_batch() {
    let mut fixture = Fixture::new();
    let image = fixture.attachment("img_1.png");
    fixture.row(Some(1), 10, Some(&image));
    fixture.row(Some(2), 20, None);
    fixture.row(Some(3), 30, None);
    fixture.session_entry(-5, 40);
    // Row 3 fails mid-transaction, after rows 1 and 2 were deleted.
    fixture.conn.lock().unwrap().execute_batch(
        "CREATE TRIGGER fail_delete BEFORE DELETE ON clipboard_history WHEN old.id = 3
             BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END;",
    ).unwrap();

    let result = fixture.delete(&[confirmed(-5, 40), confirmed(1, 10), confirmed(2, 20), confirmed(3, 30)]);
    assert!(result.is_err());
    assert_eq!(fixture.ids(), vec![1, 2, 3]);
    assert_eq!(fixture.session.len(), 1);
    assert!(fixture.pending().is_none());
    fixture.sweep();
    assert!(image.exists());
}

#[test]
fn a_reused_id_fails_the_batch_and_the_new_entry_survives() {
    let mut fixture = Fixture::new();
    fixture.row(Some(1), 10, None);
    fixture.row(Some(2), 20, None);
    fixture.row(Some(3), 30, None);
    // Confirmed: entries 2 and 3 (the highest ID). Meanwhile 3 is deleted
    // and the next copy gets its ID back.
    let selection = [confirmed(2, 20), confirmed(3, 30)];
    fixture.conn.lock().unwrap().execute("DELETE FROM clipboard_history WHERE id = 3", []).unwrap();
    assert_eq!(fixture.row(None, 50, None), 3);

    let error = fixture.delete(&selection).unwrap_err().to_string();
    assert!(error.contains(SELECTION_CHANGED), "{error}");
    assert_eq!(fixture.ids(), vec![1, 2, 3]);
}

#[test]
fn a_changed_pin_or_missing_entry_fails_the_batch() {
    let mut fixture = Fixture::new();
    fixture.row(Some(1), 10, None);
    fixture.row(Some(2), 20, None);
    fixture.session_entry(-7, 70);
    fixture.conn.lock().unwrap().execute("UPDATE clipboard_history SET is_pinned = 1 WHERE id = 2", []).unwrap();

    let pinned_changed = fixture.delete(&[confirmed(1, 10), confirmed(2, 20)]).unwrap_err();
    assert!(pinned_changed.to_string().contains(SELECTION_CHANGED));
    let missing = fixture.delete(&[confirmed(1, 10), confirmed(9, 90)]).unwrap_err();
    assert!(missing.to_string().contains(SELECTION_CHANGED));
    let session_gone = fixture.delete(&[confirmed(1, 10), confirmed(-8, 70)]).unwrap_err();
    assert!(session_gone.to_string().contains(SELECTION_CHANGED));
    assert_eq!(fixture.ids(), vec![1, 2]);
    assert_eq!(fixture.session.len(), 1);

    let pinned = ConfirmedEntry { id: 2, created_at: 20, is_pinned: true };
    assert_eq!(fixture.delete(&[confirmed(1, 10), pinned, confirmed(-7, 70)]).unwrap(), 3);
    assert!(fixture.ids().is_empty());
    assert!(fixture.session.is_empty());
}

#[test]
fn attachments_go_only_when_nothing_else_references_them() {
    let mut fixture = Fixture::new();
    let alone = fixture.attachment("img_1.png");
    let kept_by_history = fixture.attachment("img_2.png");
    let kept_by_favorite = fixture.attachment("img_3.png");
    fixture.row(Some(1), 10, Some(&alone));
    fixture.row(Some(2), 20, Some(&kept_by_history));
    fixture.row(Some(3), 30, Some(&kept_by_history));
    fixture.row(Some(4), 40, Some(&kept_by_favorite));
    fixture.conn.lock().unwrap().execute(
        "INSERT INTO favorites (content_type, content, html_content, sort_order, created_at, updated_at)
             VALUES ('rich_text', 'body', ?1, 1, 1, 1)",
        [format!("<img src=\"file://{}\">", kept_by_favorite.display())],
    ).unwrap();

    // The same entry twice counts once; the count is what was deleted.
    let deleted = fixture
        .delete(&[confirmed(1, 10), confirmed(2, 20), confirmed(4, 40), confirmed(4, 40)])
        .unwrap();
    assert_eq!(deleted, 3);
    fixture.sweep();
    assert!(alone.exists());
    let conn = fixture.conn.lock().unwrap();
    assert_eq!(conn.query_row("SELECT count(*) FROM deleted_history", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
    assert_eq!(conn.query_row("SELECT count(*) FROM pending_attachment_deletions", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    conn.execute("UPDATE deleted_history SET expires_at=0", []).unwrap();
    assert_eq!(expire_deletions(&conn, &fixture.root, chrono::Utc::now().timestamp_millis()).unwrap(), 3);
    drop(conn);
    fixture.sweep();
    assert!(!alone.exists());
    assert!(kept_by_history.exists());
    assert!(kept_by_favorite.exists());
    assert_eq!(fixture.ids(), vec![3]);
}

fn rows(conn: &Connection, query: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut stmt = conn.prepare(query).unwrap();
    let columns = stmt.column_count();
    let result = stmt.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap().collect::<rusqlite::Result<_>>().unwrap();
    result
}

#[test]
fn deletion_round_trips_every_column_and_tag_for_single_batch_and_clear() {
    let mut fixture = Fixture::new();
    fixture.row(None, 10, None);
    fixture.row(None, 20, None);
    let image = fixture.attachment("img_123456.png");
    fixture.row(None, 30, Some(&image));
    fixture.row(None, 40, None);
    fixture.session_entry(-1, 50);
    let conn = fixture.conn.lock().unwrap();
    conn.execute_batch(
        "ALTER TABLE clipboard_history ADD COLUMN extra TEXT NOT NULL DEFAULT 'future';
         UPDATE clipboard_history SET extra='preserved', note='note', use_count=8, last_used_at=60;
         UPDATE clipboard_history SET content_type='rich_text',html_content='<b>text 20</b>',
             is_pinned=1,pinned_order=23,sort_at=14,tags='[\"work\"]',tags_updated_at=9 WHERE id=2;
         UPDATE clipboard_history SET image_width=640,image_height=480,ocr_text='scan text' WHERE id=3;
         INSERT INTO entry_tags VALUES(2,'work'),(4,'legacy');",
    ).unwrap();
    run_migrations(&conn).unwrap();
    run_migrations(&conn).unwrap();
    let history = "SELECT * FROM clipboard_history ORDER BY is_pinned DESC,pinned_order DESC,sort_at DESC,id DESC";
    let tags = "SELECT * FROM entry_tags ORDER BY entry_id,tag";
    let before = (rows(&conn, history), rows(&conn, tags));
    drop(conn);
    let pin = ConfirmedEntry { is_pinned: true, ..confirmed(2, 20) };
    for selection in [Some(vec![pin]), Some(vec![confirmed(1,10), pin, confirmed(3,30), confirmed(4,40), confirmed(-1,50)]), None] {
        let deletion = delete_history(&fixture.conn.lock().unwrap(), &mut fixture.session, selection.as_deref()).unwrap().unwrap();
        assert_eq!(deletion.pending.count, selection.as_ref().map_or(3, Vec::len));
        if selection.is_none() {
            assert_eq!(fixture.ids(), [2, 4]);
            assert!(delete_history(&fixture.conn.lock().unwrap(), &mut fixture.session, None).unwrap().is_none());
        }
        let restored = fixture.undo(Some(deletion.pending.undo_id)).unwrap();
        assert_eq!(restored.count, deletion.pending.count);
        assert!(restored.next.is_none());
        assert_eq!(restored.identities.into_iter().collect::<std::collections::HashSet<_>>(), deletion.identities);
        let conn = fixture.conn.lock().unwrap();
        assert_eq!((rows(&conn, history), rows(&conn, tags)), before);
        assert_eq!(fixture.session[0].id, -1);
        assert!(image.exists());
    }
}

#[test]
fn failed_undo_keeps_stored_and_session_deletions_for_another_attempt() {
    let mut fixture = Fixture::new();
    fixture.row(None, 10, None);
    fixture.row(None, 20, None);
    fixture.session_entry(-1, 30);
    fixture.conn.lock().unwrap().execute("INSERT INTO entry_tags VALUES(1,'work')", []).unwrap();
    fixture.delete(&[confirmed(1, 10), confirmed(2, 20), confirmed(-1, 30)]).unwrap();
    let snapshot = || {
        let conn = fixture.conn.lock().unwrap();
        (rows(&conn, "SELECT * FROM deleted_history ORDER BY id"),
         rows(&conn, "SELECT * FROM temp.deleted_session_history"))
    };
    let before = snapshot();
    fixture.conn.lock().unwrap().execute_batch(
        "CREATE TEMP TRIGGER stop_undo BEFORE DELETE ON deleted_history
         BEGIN SELECT RAISE(ABORT, 'undo write failed'); END;",
    ).unwrap();
    let err = undo_deletion(&fixture.repo, &fixture.conn.lock().unwrap(), &mut fixture.session, None).unwrap_err();
    assert!(err.to_string().contains("undo write failed"));
    assert_eq!(snapshot(), before);
    assert!(fixture.ids().is_empty());
    assert!(rows(&fixture.conn.lock().unwrap(), "SELECT * FROM entry_tags").is_empty());
    assert!(fixture.session.is_empty());
    fixture.conn.lock().unwrap().execute_batch("DROP TRIGGER stop_undo").unwrap();
    assert_eq!(fixture.undo(None).unwrap().count, 3);
    assert_eq!(fixture.ids(), [1,2]);
    assert_eq!(fixture.session[0].id, -1);
}

#[test]
fn successive_undos_preserve_reused_ids_and_return_the_previous_batch() {
    let mut fixture = Fixture::new();
    assert_eq!(fixture.row(None, 10, None), 1);
    fixture.delete(&[confirmed(1, 10)]).unwrap();
    let first = fixture.pending().unwrap();
    assert_eq!(fixture.row(None, 20, None), 1);
    fixture.delete(&[confirmed(1, 20)]).unwrap();
    let second = fixture.pending().unwrap();
    assert_ne!(first.undo_id, second.undo_id);
    assert_eq!(fixture.row(None, 30, None), 1);
    let newest = fixture.undo(None).unwrap();
    assert_eq!(newest.identities[0].created_at, 20);
    assert_ne!(newest.identities[0].id, 1);
    assert_eq!(newest.next, Some(first));
    let oldest = fixture.undo(None).unwrap();
    assert_ne!(oldest.identities[0].id, newest.identities[0].id);
    assert_eq!(oldest.identities[0].created_at, 10);
    assert!(oldest.next.is_none());
    assert_eq!(fixture.repo.get_entry_by_id(1).unwrap().unwrap().created_at, 30);
    assert_eq!(fixture.ids().len(), 3);
}

#[test]
fn recaptured_rich_text_merges_only_exact_formats_and_keeps_metadata() {
    for (kind, html, merges) in [
        ("rich_text", Some("<b>text</b>"), true),
        ("rich_text", Some("<i>text</i>"), false),
        ("rich_text", None, false),
        ("text", Some("<b>text</b>"), false),
    ] {
        let mut fixture = Fixture::new();
        fixture.row(None, 10, None);
        fixture.conn.lock().unwrap().execute_batch(
            "UPDATE clipboard_history SET content_type='rich_text',content='text',html_content='<b>text</b>',
                 note='old note',tags='[\"work\"]',use_count=4,is_pinned=1,pinned_order=12;
             INSERT INTO entry_tags VALUES (1,'work');"
        ).unwrap();
        fixture.delete(&[ConfirmedEntry { is_pinned: true, ..confirmed(1,10) }]).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        fixture.row(None, now, None);
        let conn = fixture.conn.lock().unwrap();
        conn.execute("UPDATE clipboard_history SET content_type=?1,content='text',html_content=?2,
            note='new note',tags='[\"recent\"]',use_count=3", rusqlite::params![kind,html]).unwrap();
        conn.execute("INSERT INTO entry_tags VALUES(1,'recent')", []).unwrap();
        drop(conn);
        let result = fixture.undo(None).unwrap();
        let current = fixture.repo.get_entry_by_id(1).unwrap().unwrap();
        assert_eq!(current.created_at, now);
        assert_eq!(current.html_content.as_deref(), html);
        if merges {
            assert_eq!(fixture.ids(), [1]);
            assert_eq!(result.identities[0].id, 1);
            assert!(current.is_pinned);
            assert_eq!((current.pinned_order, current.use_count), (12,7));
            assert_eq!(current.note, "new note\nold note");
            assert_eq!(current.tags, ["recent", "work"]);
            assert_eq!(rows(&fixture.conn.lock().unwrap(), "SELECT * FROM entry_tags").len(), 2);
        } else {
            assert_eq!(fixture.ids().len(), 2);
            let old = fixture.repo.get_entry_by_id(result.identities[0].id).unwrap().unwrap();
            assert_eq!(old.html_content.as_deref(), Some("<b>text</b>"));
            assert_eq!(old.note, "old note");
            assert_eq!(old.created_at, 10);
        }
    }
}

#[test]
fn expired_batches_and_clock_rollback_are_not_undoable() {
    for delta in [0, 86_400_000] {
        let mut fixture = Fixture::new();
        fixture.row(None, 10, None);
        fixture.session_entry(-1, 20);
        fixture.delete(&[confirmed(1,10),confirmed(-1,20)]).unwrap();
        let pending = fixture.pending().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        assert!((59_000..=60_000).contains(&(pending.expires_at - now)));
        let conn = fixture.conn.lock().unwrap();
        for table in ["deleted_history","temp.deleted_session_history"] {
            conn.execute(&format!("UPDATE {table} SET expires_at=?"), [now + delta]).unwrap();
        }
        assert_eq!(next_expiry(&conn, now).unwrap(), Some(now));
        drop(conn);
        assert!(fixture.pending().is_none());
        assert!(fixture.undo(Some(pending.undo_id)).unwrap_err().to_string().contains(UNDO_EXPIRED));
        let conn = fixture.conn.lock().unwrap();
        assert_eq!(expire_deletions(&conn, &fixture.root, now).unwrap(), 2);
        assert!(next_expiry(&conn, now).unwrap().is_none());
    }
}

#[test]
fn only_persistent_entries_can_be_undone_after_reopening_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clipboard.db");
    let open = || crate::database::init_db(path.to_str().unwrap()).unwrap();
    let conn = open();
    conn.execute_batch("INSERT INTO clipboard_history(content_type,content,preview,timestamp,source_app,created_at)
        VALUES('text','stored','stored',10,'Notes',10)").unwrap();
    let mut fixture = Fixture::new();
    fixture.session_entry(-1, 20);
    fixture.session[0].content = "never stored in the main database".into();
    let pending = delete_history(&conn, &mut fixture.session, None).unwrap().unwrap().pending;
    assert_eq!(pending.count, 2);
    assert_eq!(conn.query_row("PRAGMA temp_store", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    drop(conn);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(12).any(|chunk| chunk == b"never stored"));
    let conn = open();
    let reopened = pending_deletion(&conn).unwrap().unwrap();
    assert_eq!(reopened.undo_id, pending.undo_id);
    assert_eq!(reopened.count, 1);
    let writer = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(writer.clone());
    let restored = undo_deletion(&repo, &writer.lock().unwrap(), &mut fixture.session, None).unwrap();
    assert_eq!(restored.count, 1);
    assert_eq!(repo.get_entry_by_id(1).unwrap().unwrap().content, "stored");
    assert!(fixture.session.is_empty());
}

#[test]
fn pending_rows_keep_referenced_files_during_other_sweeps() {
    let mut fixture = Fixture::new();
    let persistent = fixture.attachment("img_persistent.png");
    fixture.row(None, 10, Some(&persistent));
    let temporary = fixture.root.join("session/attachments/img_temporary.png");
    std::fs::create_dir_all(temporary.parent().unwrap()).unwrap();
    std::fs::write(&temporary, include_bytes!("../../../../icons/tray-icon.png")).unwrap();
    fixture.session_entry(-1, 20);
    fixture.session[0].content_type = "image".into();
    fixture.session[0].content = temporary.to_str().unwrap().into();
    fixture.delete(&[confirmed(1,10),confirmed(-1,20)]).unwrap();
    let conn = fixture.conn.lock().unwrap();
    SqliteClipboardRepository::queue_attachment_deletions(&conn, std::slice::from_ref(&persistent), 0).unwrap();
    let sweep = || fixture.repo.sweep_attachment_deletions(
        &conn, &fixture.root, vec![temporary.clone()], fixture.session.iter(),
    ).unwrap();
    sweep();
    assert!(persistent.exists() && temporary.exists());
    conn.execute_batch("UPDATE deleted_history SET expires_at=0;
        UPDATE temp.deleted_session_history SET expires_at=0").unwrap();
    expire_deletions(&conn, &fixture.root, chrono::Utc::now().timestamp_millis()).unwrap();
    sweep();
    assert!(!persistent.exists() && !temporary.exists());
}

#[test]
fn an_unreadable_image_does_not_block_later_deletions() {
    let mut fixture = Fixture::new();
    fixture.row(Some(1), 10, None);
    fixture.row(Some(2), 20, None);
    fixture.conn.lock().unwrap().execute(
        "UPDATE clipboard_history SET content_type='image',content='enc1:unreadable' WHERE id=1", [],
    ).unwrap();
    fixture.delete(&[confirmed(1, 10)]).unwrap();
    fixture.conn.lock().unwrap().execute("UPDATE deleted_history SET expires_at=0", []).unwrap();
    fixture.delete(&[confirmed(2, 20)]).unwrap();
    let later = fixture.pending().unwrap();
    let conn = fixture.conn.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    assert_eq!(expire_deletions(&conn, &fixture.root, now).unwrap(), 1);
    assert_eq!(next_expiry(&conn, now).unwrap(), Some(later.expires_at));
    assert_eq!(expire_deletions(&conn, &fixture.root, later.expires_at).unwrap(), 1);
    assert!(next_expiry(&conn, later.expires_at).unwrap().is_none());
    assert!(rows(&conn, "SELECT * FROM pending_attachment_deletions").is_empty());
}

#[test]
fn failed_attachment_registration_preserves_the_expired_batch() {
    let mut fixture = Fixture::new();
    let image = fixture.attachment("img_kept.png");
    fixture.row(None, 10, Some(&image));
    fixture.session_entry(-1, 20);
    fixture.delete(&[confirmed(1,10),confirmed(-1,20)]).unwrap();
    let expiry = fixture.pending().unwrap().expires_at;
    let conn = fixture.conn.lock().unwrap();
    conn.execute_batch("CREATE TEMP TRIGGER stop_queue BEFORE INSERT ON pending_attachment_deletions
        BEGIN SELECT RAISE(ABORT,'queue failed'); END;").unwrap();
    assert!(expire_deletions(&conn, &fixture.root, expiry).is_err());
    assert_eq!(rows(&conn, "SELECT * FROM deleted_history").len(), 1);
    assert_eq!(rows(&conn, "SELECT * FROM temp.deleted_session_history").len(), 1);
    assert!(rows(&conn, "SELECT * FROM pending_attachment_deletions").is_empty());
    assert!(image.exists());
}

#[cfg(not(feature = "portable"))]
#[test]
fn merging_a_protected_entry_encrypts_the_new_copy_and_retains_both_tags() {
    use crate::infrastructure::repository::tag_repo::{SqliteTagRepository, TagRepository};
    use crate::infrastructure::encryption::is_modern_ciphertext;
    let mut fixture = Fixture::new();
    fixture.row(None, 10, None);
    let tags = SqliteTagRepository::new(fixture.conn.clone());
    tags.update_entry_tags(1, vec!["password".into()]).unwrap();
    fixture.delete(&[confirmed(1,10)]).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    fixture.row(None, now, None);
    fixture.conn.lock().unwrap().execute("UPDATE clipboard_history SET content='text 10'", []).unwrap();
    tags.update_entry_tags(1, vec!["work".into()]).unwrap();
    let result = fixture.undo(None).unwrap();
    assert_eq!(result.identities[0].created_at, now);
    let item = fixture.repo.get_entry_by_id(1).unwrap().unwrap();
    assert_eq!(item.tags, ["password", "work"]);
    assert_eq!(item.content, "text 10");
    let conn = fixture.conn.lock().unwrap();
    let raw: String = conn.query_row("SELECT content FROM clipboard_history", [], |row| row.get(0)).unwrap();
    assert!(is_modern_ciphertext(&raw));
}

#[test]
fn undo_by_id_and_session_recapture_leave_the_other_batch_available() {
    let mut fixture = Fixture::new();
    fixture.session_entry(-1, 10);
    fixture.session[0].note = "previous note".into();
    fixture.delete(&[confirmed(-1,10)]).unwrap();
    let older = fixture.pending().unwrap();
    fixture.row(None, 20, None);
    fixture.delete(&[confirmed(1,20)]).unwrap();
    let newer = fixture.pending().unwrap();
    fixture.session_entry(-2, chrono::Utc::now().timestamp_millis());
    let result = fixture.undo(Some(older.undo_id)).unwrap();
    assert_eq!(result.next, Some(newer));
    assert_eq!(result.identities[0].id, -2);
    assert_eq!(fixture.session.len(), 1);
    assert_eq!(fixture.session[0].note, "previous note");
    assert_eq!(fixture.undo(None).unwrap().identities[0].created_at, 20);
    assert!(fixture.pending().is_none());
}

#[test]
fn undoing_a_clear_preserves_distinct_session_entries_with_the_same_text() {
    let mut fixture = Fixture::new();
    fixture.session_entry(-1, 10);
    fixture.session_entry(-2, 20);
    fixture.session[0].note = "earlier".into();
    fixture.session[1].note = "later".into();
    let deletion = delete_history(&fixture.conn.lock().unwrap(), &mut fixture.session, None).unwrap().unwrap();
    assert_eq!(deletion.pending.count, 2);
    let restored = fixture.undo(None).unwrap();
    assert_eq!(restored.count, 2);
    assert_eq!(fixture.session.len(), 2);
    assert_eq!(fixture.session[0].note, "earlier");
    assert_eq!(fixture.session[1].note, "later");
}

#[test]
fn a_clock_change_between_expiry_batches_cannot_restore_half_a_deletion() {
    let mut fixture = Fixture::new();
    let conn = fixture.conn.lock().unwrap();
    conn.execute_batch(
        "WITH RECURSIVE ids(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM ids WHERE id<501)
         INSERT INTO clipboard_history(content_type,content,source_app,timestamp,preview,created_at,sort_at)
         SELECT 'text',id,'Notes',id,'stored',id,id FROM ids;",
    ).unwrap();
    let pending = delete_history(&conn, &mut fixture.session, None).unwrap().unwrap().pending;
    assert_eq!(expire_deletions(&conn, &fixture.root, pending.expires_at).unwrap(), 500);
    assert!(pending_deletion(&conn).unwrap().is_none());
    let now = chrono::Utc::now().timestamp_millis();
    assert_eq!(expire_deletions(&conn, &fixture.root, now).unwrap(), 1);
    assert!(next_expiry(&conn, now).unwrap().is_none());
}

#[test]
fn temporary_references_defer_an_existing_attachment_cleanup_request() {
    let mut fixture = Fixture::new();
    let image = fixture.attachment("img_temporary_owner.png");
    fixture.session_entry(-1, 10);
    fixture.session[0].content_type = "image".into();
    fixture.session[0].content = image.to_str().unwrap().into();
    fixture.delete(&[confirmed(-1,10)]).unwrap();
    let expiry = fixture.pending().unwrap().expires_at;
    SqliteClipboardRepository::queue_attachment_deletions(
        &fixture.conn.lock().unwrap(), std::slice::from_ref(&image), 0,
    ).unwrap();
    fixture.sweep();
    assert!(image.exists());
    let conn = fixture.conn.lock().unwrap();
    assert_eq!(rows(&conn, "SELECT * FROM pending_attachment_deletions").len(), 1);
    expire_deletions(&conn, &fixture.root, expiry).unwrap();
    drop(conn);
    fixture.sweep();
    assert!(!image.exists());
}
