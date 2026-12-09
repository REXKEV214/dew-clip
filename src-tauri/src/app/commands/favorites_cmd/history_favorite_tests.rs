use super::*;
use crate::infrastructure::repository::{migrations, settings_repo, tag_repo};
use std::sync::{Arc, Mutex};

fn state() -> DbState {
    state_with_connection(Connection::open_in_memory().unwrap())
}

#[test]
fn deleting_a_favorite_rechecks_its_identity_before_removing_files() {
    let state = state();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.png");
    std::fs::write(&source, b"replacement").unwrap();
    let favorites = dir.path().join(FAVORITES_DIR);
    let stored = store_files(&favorites, &[source]).unwrap();
    let media = favorites.join(&stored);
    let favorite = repo::insert(&state.conn.lock().unwrap(), &NewFavorite {
        content_type: "image", content: &stored, html_content: None,
        preview: "photo", source_app: "Finder",
    }, 12).unwrap();
    let delete = |time| delete_matching_favorite(&state, dir.path(), favorite.id, Some(time));
    assert_eq!(delete(11).unwrap_err().to_string(), favorite_changed().to_string());
    assert_eq!(std::fs::read(&media).unwrap(), b"replacement");
    assert!(repo::get(&state.conn.lock().unwrap(), favorite.id).unwrap().is_some());
    delete(12).unwrap();
    assert!(!media.exists());
    assert!(repo::get(&state.conn.lock().unwrap(), favorite.id).unwrap().is_none());
}

fn state_with_connection(conn: Connection) -> DbState {
    migrations::run_migrations(&conn).unwrap();
    let conn = Arc::new(Mutex::new(conn));
    DbState {
        repo: SqliteClipboardRepository::new(conn.clone()),
        settings_repo: settings_repo::SqliteSettingsRepository::new(conn.clone()),
        tag_repo: tag_repo::SqliteTagRepository::new(conn.clone()),
        conn,
    }
}

fn entry(content_type: &str, content: &str) -> ClipboardEntry {
    serde_json::from_value(serde_json::json!({
        "id": -1,
        "content_type": content_type,
        "content": content,
        "source_app": "Notes",
        "timestamp": 100,
        "created_at": 100,
        "preview": "History preview",
        "is_pinned": false
    }))
    .unwrap()
}

fn tags(values: &[&str]) -> Vec<String> {
    values.iter().map(|tag| tag.to_string()).collect()
}

fn draft<'a>(
    title: &'a str,
    tags: &'a [String],
    prepared: &'a PreparedFavoriteEntry,
) -> FavoriteEntryDraft<'a> {
    FavoriteEntryDraft {
        title: Some(title),
        tags: Some(tags),
        update_existing: prepared.version.existing.is_some(),
        version: Some(&prepared.version),
    }
}

fn preflight(conn: &Connection, entry: &ClipboardEntry) -> PreparedFavoriteEntry {
    prepare(conn, entry, &encryption::ReadOnlyDecryption::default()).unwrap()
}

fn save_text_from_entry(
    conn: &Connection,
    entry: &ClipboardEntry,
    protected: bool,
    draft: &FavoriteEntryDraft<'_>,
    now: i64,
) -> AppResult<SavedFavorite> {
    let tx = conn.unchecked_transaction()?;
    check_source_version(entry, draft)?;
    let saved = write_text_favorite(&tx, entry, protected, draft, now)?;
    tx.commit()?;
    Ok(saved)
}

fn meta_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM favorite_meta", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn text_titles_and_tags_are_normalized_and_empty_values_need_no_meta_row() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let first = entry("text", "First note");
    let prepared = preflight(&conn, &first);
    let saved = save_text_from_entry(
        &conn,
        &first,
        false,
        &draft("  ", &tags(&["  "]), &prepared),
        1,
    )
    .unwrap();
    assert!(!saved.updated_existing);
    assert_eq!(meta_count(&conn), 0);

    let second = entry("text", "Second note");
    let prepared = preflight(&conn, &second);
    let title = format!("  {}  ", "標".repeat(82));
    let tags = tags(&[
        " Work ", "WORK", "a", "b", "c", "d", "e", "f", "g", "omitted",
    ]);
    let saved =
        save_text_from_entry(&conn, &second, false, &draft(&title, &tags, &prepared), 2).unwrap();
    assert_eq!(saved.favorite.title, "標".repeat(80));
    assert_eq!(
        saved.favorite.tags,
        ["Work", "a", "b", "c", "d", "e", "f", "g"]
    );
    assert_eq!(meta_count(&conn), 1);
}

#[test]
fn an_existing_rich_phrase_keeps_its_html_and_order_and_can_clear_its_meta() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let mut original = entry("rich_text", "Formatted phrase");
    original.html_content = Some("<b>Formatted phrase</b>".into());
    let prepared = preflight(&conn, &original);
    let saved = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Original", &tags(&["Work"]), &prepared),
        1,
    )
    .unwrap();
    let prepared = preflight(&conn, &original);
    let updated =
        save_text_from_entry(&conn, &original, false, &draft("", &[], &prepared), 2).unwrap();
    assert!(updated.updated_existing && updated.wrote);
    assert_eq!(updated.favorite.id, saved.favorite.id);
    assert_eq!(updated.favorite.created_at, saved.favorite.created_at);
    assert_eq!(updated.favorite.sort_order, saved.favorite.sort_order);
    assert_eq!(updated.favorite.html_content, original.html_content);
    assert_eq!(meta_count(&conn), 0);
}

#[test]
fn a_concurrent_add_fills_empty_titles_and_merges_tags_without_overwriting() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let original = entry("text", "Concurrent phrase");
    let prepared = preflight(&conn, &original);
    let concurrent = tags(&["Work", "one", "two", "three", "four", "five", "six"]);
    let saved = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("", &concurrent, &prepared),
        1,
    )
    .unwrap();
    let incoming = tags(&["work", "seven", "eight"]);
    let updated = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Filled", &incoming, &prepared),
        2,
    )
    .unwrap();
    assert_eq!(updated.favorite.id, saved.favorite.id);
    assert_eq!(updated.favorite.title, "Filled");
    assert_eq!(
        updated.favorite.tags,
        ["Work", "one", "two", "three", "four", "five", "six", "seven"]
    );
    assert!(updated.tags_truncated);
    let again = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Other title", &[], &prepared),
        3,
    )
    .unwrap();
    assert_eq!(again.favorite.title, "Filled");
    assert_eq!(again.favorite.tags, updated.favorite.tags);
    assert!(!again.wrote);

    let legacy = FavoriteEntryDraft {
        title: None,
        tags: None,
        update_existing: false,
        version: None,
    };
    let again = save_text_from_entry(&conn, &original, false, &legacy, 4).unwrap();
    assert_eq!(again.favorite.title, "Filled");
    assert_eq!(again.favorite.tags, updated.favorite.tags);
    let json = serde_json::to_value(AddedFavoriteEntry {
        view: FavoriteView {
            favorite: again.favorite,
            paths: vec![],
        },
        updated_existing: again.updated_existing,
        tags_truncated: again.tags_truncated,
    })
    .unwrap();
    assert_eq!(json["content"], original.content);
    assert_eq!(json["paths"], serde_json::json!([]));
    assert_eq!(json["updated_existing"], true);
}

#[test]
fn a_stale_update_returns_the_plain_conflict_after_edit_or_replacement() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let original = entry("text", "Existing phrase");
    let initial = preflight(&conn, &original);
    let saved = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Original", &[], &initial),
        1,
    )
    .unwrap();
    let old = preflight(&conn, &original);
    repo::set_meta(
        &conn,
        &saved.favorite,
        "Edited elsewhere",
        &tags(&["new"]),
        2,
    )
    .unwrap();
    let unrelated = entry("text", "Unrelated favorite");
    let unrelated_prepared = preflight(&conn, &unrelated);
    let unrelated = save_text_from_entry(
        &conn,
        &unrelated,
        false,
        &draft("Other", &[], &unrelated_prepared),
        2,
    )
    .unwrap();
    conn.execute(
        "UPDATE favorite_meta SET tags = 'invalid' WHERE favorite_id = ?",
        [unrelated.favorite.id],
    )
    .unwrap();
    let conflict = save_text_from_entry(&conn, &original, false, &draft("Draft", &[], &old), 2)
        .err()
        .unwrap();
    assert_eq!(
        serde_json::to_value(conflict).unwrap(),
        "[validation] favorite_changed"
    );
    assert!(prepare(&conn, &original, &encryption::ReadOnlyDecryption::default()).is_err());
    repo::delete(&conn, unrelated.favorite.id).unwrap();

    let prepared = preflight(&conn, &original);
    assert_eq!(
        prepared.version.existing.as_ref().unwrap().title,
        "Edited elsewhere"
    );

    repo::delete(&conn, saved.favorite.id).unwrap();
    let fresh = preflight(&conn, &original);
    let replacement = save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Edited elsewhere", &tags(&["new"]), &fresh),
        3,
    )
    .unwrap();
    assert_eq!(replacement.favorite.id, saved.favorite.id);
    let conflict =
        save_text_from_entry(&conn, &original, false, &draft("Draft", &[], &prepared), 4)
            .err()
            .unwrap();
    assert_eq!(conflict.to_string(), "[validation] favorite_changed");
    let prepared = preflight(&conn, &original);
    assert_eq!(prepared.version.existing.as_ref().unwrap().created_at, 3);
    let updated =
        save_text_from_entry(&conn, &original, false, &draft("Draft", &[], &prepared), 5).unwrap();
    assert_eq!(updated.favorite.title, "Draft");
}

#[test]
fn editing_the_source_text_or_html_refreshes_the_summary_and_version() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let mut original = entry("rich_text", "Before");
    original.html_content = Some("<b>Before</b>".into());
    let prepared = preflight(&conn, &original);
    for (content, html) in [("Before", "<i>Before</i>"), ("After", "<b>After</b>")] {
        let mut changed = original.clone();
        changed.content = content.into();
        changed.html_content = Some(html.into());
        let conflict =
            save_text_from_entry(&conn, &changed, false, &draft("Draft", &[], &prepared), 1)
                .err()
                .unwrap();
        assert_eq!(conflict.to_string(), "[validation] favorite_changed");
        let updated = preflight(&conn, &changed);
        assert_eq!(updated.source.text, content);
        assert_ne!(
            updated.version.source_fingerprint,
            prepared.version.source_fingerprint
        );
    }
    assert!(repo::list(&conn).unwrap().is_empty());
}

#[cfg(not(feature = "portable"))]
#[test]
fn text_save_checks_persisted_content_and_sensitivity_from_another_connection() {
    let uri = format!("file:{}?mode=memory&cache=shared", uuid::Uuid::new_v4());
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
        | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
        | rusqlite::OpenFlags::SQLITE_OPEN_URI;
    let state = state_with_connection(Connection::open_with_flags(&uri, flags).unwrap());
    let writer = Connection::open_with_flags(&uri, flags).unwrap();
    writer.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
         VALUES (1, 'text', 'Before', 'Notes', 100, 100, 'Before')", [],
    ).unwrap();
    let preflight = || {
        let conn = state.conn.lock().unwrap();
        let key = encryption::ReadOnlyDecryption::default();
        let (entry, _) = find_source(
            &state.repo,
            &conn,
            &VecDeque::new(),
            1,
            Some(100),
            Some(&key),
        )
        .unwrap();
        prepare(&conn, &entry, &key).unwrap()
    };
    let session = SessionHistory(std::sync::RwLock::new(VecDeque::new()));
    let original = preflight();
    writer
        .execute(
            "UPDATE clipboard_history SET content = 'After' WHERE id = 1",
            [],
        )
        .unwrap();
    let tags = tags(&["private"]);
    let error = save_text_or_prepare_media(
        &state,
        &session,
        1,
        Some(100),
        &draft("Title", &tags, &original),
        2,
    )
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "[validation] favorite_changed");
    assert!(repo::list(&writer).unwrap().is_empty());

    let refreshed = preflight();
    writer
        .execute(
            "INSERT INTO entry_tags (entry_id, tag) VALUES (1, 'sensitive')",
            [],
        )
        .unwrap();
    let EntrySave::Saved(result) = save_text_or_prepare_media(
        &state,
        &session,
        1,
        Some(100),
        &draft("Title", &tags, &refreshed),
        3,
    )
    .unwrap() else {
        panic!("text should be saved directly");
    };
    assert_eq!(result.favorite.content, "After");
    assert_eq!(result.favorite.tags, ["private"]);
    assert!(result.favorite.is_encrypted);
    let raw_title: String = writer
        .query_row(
            "SELECT title FROM favorite_meta WHERE favorite_id = ?",
            [result.favorite.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(encryption::is_modern_ciphertext(&raw_title));
}

#[test]
fn history_lookup_matches_session_records_and_refuses_a_reused_database_id() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let negative = entry("text", "Session capture");
    let mut zero = entry("text", "Zero id");
    zero.id = 0;
    let mut positive = entry("text", "Session capture awaiting persistence");
    positive.id = 1;
    let items = VecDeque::from([negative, zero, positive]);
    let decryption = encryption::ReadOnlyDecryption::default();
    for original in &items {
        let (found, _) = find_source(
            &state.repo,
            &conn,
            &items,
            original.id,
            Some(100),
            Some(&decryption),
        )
        .unwrap();
        assert_eq!(found.content, original.content);
        assert!(find_source(&state.repo, &conn, &items, original.id, Some(101), None).is_err());
    }
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
         VALUES (1, 'text', 'Replacement', 'Notes', 101, 101, 'Replacement')", [],
    ).unwrap();
    let error = find_source(&state.repo, &conn, &items, 1, Some(100), None).unwrap_err();
    assert!(error.to_string().contains("favorite_entry_missing"));
    assert_eq!(
        find_source(&state.repo, &conn, &items, 1, Some(101), None)
            .unwrap()
            .0
            .content,
        "Replacement"
    );
}

#[cfg(not(feature = "portable"))]
#[test]
fn preparation_finds_long_encrypted_text_and_counts_tags_without_writing() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let original = entry("text", &"Full text ".repeat(100));
    let cipher = |value| encryption::encrypt_value(value).unwrap();
    conn.execute(
        "INSERT INTO clipboard_history (id, content_type, content, source_app, timestamp, created_at, preview)
         VALUES (1, 'text', ?1, 'Notes', 100, 100, ?2)",
        [cipher(&original.content), cipher(&original.preview)],
    ).unwrap();
    let same_preview = entry("text", &format!("{}different", original.content));
    let initial = preflight(&conn, &same_preview);
    save_text_from_entry(
        &conn,
        &same_preview,
        false,
        &draft("Other", &tags(&["Work", "z"]), &initial),
        1,
    )
    .unwrap();
    let initial = preflight(&conn, &original);
    let saved = save_text_from_entry(
        &conn,
        &original,
        true,
        &draft("Protected", &tags(&["Work", "a"]), &initial),
        2,
    )
    .unwrap();
    conn.execute(
        "INSERT INTO favorite_meta VALUES (999, 1, 'Orphan', '[\"orphan\"]', 1)",
        [],
    )
    .unwrap();
    let total_changes = || {
        conn.query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let changes = total_changes();
    let decryption = encryption::ReadOnlyDecryption::default();
    let (source, protected) = find_source(
        &state.repo,
        &conn,
        &VecDeque::new(),
        1,
        Some(100),
        Some(&decryption),
    )
    .unwrap();
    let prepared = prepare(&conn, &source, &decryption).unwrap();
    assert_eq!(source.content, original.content);
    assert!(protected);
    let existing = prepared.version.existing.unwrap();
    assert_eq!(existing.id, saved.favorite.id);
    assert_eq!(existing.title, "Protected");
    assert_eq!(prepared.tags, ["Work", "a", "z"]);
    assert_eq!(total_changes(), changes);
    assert_eq!(meta_count(&conn), 3);
}

#[test]
fn preparation_reports_corrupt_tags_instead_of_returning_an_empty_list() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let original = entry("text", "Existing phrase");
    let prepared = preflight(&conn, &original);
    let saved =
        save_text_from_entry(&conn, &original, false, &draft("Title", &[], &prepared), 1).unwrap();
    conn.execute(
        "UPDATE favorite_meta SET tags = 'invalid' WHERE favorite_id = ?",
        [saved.favorite.id],
    )
    .unwrap();
    let decryption = encryption::ReadOnlyDecryption::default();
    assert!(prepare(&conn, &original, &decryption).is_err());
    assert!(prepare(&conn, &entry("text", "Different phrase"), &decryption).is_err());
}

#[cfg(not(feature = "portable"))]
#[test]
fn sensitive_sources_protect_existing_metadata_before_it_is_updated() {
    let state = state();
    let conn = state.conn.lock().unwrap();
    let original = entry("text", "Sensitive phrase");
    let prepared = preflight(&conn, &original);
    save_text_from_entry(
        &conn,
        &original,
        false,
        &draft("Old", &tags(&["Before"]), &prepared),
        1,
    )
    .unwrap();
    let prepared = preflight(&conn, &original);
    let saved = save_text_from_entry(
        &conn,
        &original,
        true,
        &draft("Private", &tags(&["Secret"]), &prepared),
        2,
    )
    .unwrap();
    let raw: (String, String) = conn
        .query_row(
            "SELECT title, tags FROM favorite_meta WHERE favorite_id = ?",
            [saved.favorite.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(encryption::is_modern_ciphertext(&raw.0));
    assert!(encryption::is_modern_ciphertext(&raw.1));
    assert_eq!(saved.favorite.title, "Private");
    assert_eq!(saved.favorite.tags, ["Secret"]);
}

struct MediaFiles {
    dir: PathBuf,
    source: PathBuf,
}

impl MediaFiles {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("recording.mov");
        std::fs::write(&source, b"media").unwrap();
        Self { dir, source }
    }

    fn entry(&self) -> ClipboardEntry {
        entry("video", self.source.to_str().unwrap())
    }
}

impl Drop for MediaFiles {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[cfg(not(feature = "portable"))]
#[test]
fn copied_media_has_metadata_and_honors_a_new_sensitive_tag() {
    let files = MediaFiles::new();
    let original = files.entry();
    let target = files.dir.join(FAVORITES_DIR);
    let stored = copy_media(&original, &files.dir, &target).unwrap();
    let state = state();
    let prepared = preflight(&state.conn.lock().unwrap(), &original);
    let mut sensitive = original.clone();
    sensitive.tags.push("sensitive".into());
    let session = SessionHistory(std::sync::RwLock::new(VecDeque::from([sensitive])));
    let saved = save_copied_media(
        &state,
        &session,
        &original,
        false,
        &draft("Video", &tags(&["Private"]), &prepared),
        &target,
        &stored,
    )
    .unwrap();
    assert_eq!(saved.favorite.title, "Video");
    assert_eq!(saved.favorite.tags, ["Private"]);
    assert!(saved.favorite.is_encrypted);
    assert_eq!(std::fs::read(target.join(stored)).unwrap(), b"media");
}

#[test]
fn media_cleanup_preserves_the_source_when_it_changes_or_writing_meta_fails() {
    let files = MediaFiles::new();
    let original = files.entry();
    let target = files.dir.join(FAVORITES_DIR);
    let state = state();
    let prepared = preflight(&state.conn.lock().unwrap(), &original);
    let tags = tags(&["Media"]);
    let draft = draft("Video", &tags, &prepared);
    let session = SessionHistory(std::sync::RwLock::new(VecDeque::new()));
    let stored = copy_media(&original, &files.dir, &target).unwrap();
    let error = save_copied_media(&state, &session, &original, false, &draft, &target, &stored)
        .err()
        .unwrap();
    assert!(error.to_string().contains("favorite_entry_missing"));

    let mut changed = original.clone();
    changed.content.push_str(".different");
    session.0.write().unwrap().push_back(changed);
    let stored = copy_media(&original, &files.dir, &target).unwrap();
    let error = save_copied_media(&state, &session, &original, false, &draft, &target, &stored)
        .err()
        .unwrap();
    assert!(error.to_string().contains("favorite_entry_missing"));

    session.0.write().unwrap().clear();
    session.0.write().unwrap().push_back(original.clone());
    state.conn.lock().unwrap().execute_batch(
        "CREATE TRIGGER fail_meta BEFORE INSERT ON favorite_meta BEGIN SELECT RAISE(ABORT, 'metadata write failed'); END;",
    ).unwrap();
    let stored = copy_media(&original, &files.dir, &target).unwrap();
    let error = save_copied_media(&state, &session, &original, false, &draft, &target, &stored)
        .err()
        .unwrap();
    assert!(error.to_string().contains("metadata write failed"));
    assert!(target.read_dir().unwrap().next().is_none());
    let conn = state.conn.lock().unwrap();
    assert!(repo::list(&conn).unwrap().is_empty());
    assert_eq!(meta_count(&conn), 0);
    assert_eq!(std::fs::read(&files.source).unwrap(), b"media");
}
