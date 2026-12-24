use crate::app_state::{AppDataDir, SessionHistory};
use crate::services::{clipboard_ops::PASTE_LOCK, paste_queue};
use crate::database::DbState;
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::clipboard_repo::{
    deletion::{delete_history, pending_deletion, undo_deletion, PendingHistoryDeletion, RestoredHistory, UNDO_EXPIRED},
    filter::{HistoryFilter, HistorySource},
    ClipboardRepository, ClipboardSortMode, ConfirmedEntry,
    SELECTION_CHANGED,
};
#[cfg(test)]
use std::collections::HashSet;
use tauri::{AppHandle, Emitter, Manager, State};

#[cfg(test)]
mod perf_bench;

fn validate_and_repair_external_media(item: &mut ClipboardEntry, data_dir: &std::path::Path) {
    if item.content_type == "image"
        || item.content_type == "video"
        || item.content_type == "file"
        || item.is_external
    {
        if item.content.starts_with("data:") {
            item.file_preview_exists = true;
            return;
        }

        let raw_path = item.content.trim();
        if raw_path.is_empty() {
            item.file_preview_exists = false;
            return;
        }

        // Multi-file entries count as present while any file is: one moved
        // file used to show the whole entry as deleted although the rest still
        // paste. Only the first files are checked, so a huge list or a network
        // share doesn't make every page load stat thousands of paths.
        if item.content_type == "file" && raw_path.contains('\n') {
            const MAX_CHECKED_FILES: usize = 50;
            let mut paths = raw_path.lines().map(str::trim).filter(|line| !line.is_empty());
            let any_exist = paths
                .by_ref()
                .take(MAX_CHECKED_FILES)
                .any(|p| std::path::Path::new(p).exists())
                || paths.next().is_some();
            item.file_preview_exists = any_exist;
            return;
        }

        match crate::database::resolve_entry_file_path(raw_path, data_dir) {
            Some(path) => {
                if path.as_os_str() != raw_path {
                    item.content = path.to_string_lossy().to_string();
                }
                item.file_preview_exists = true;
            }
            None => item.file_preview_exists = false,
        }
    }
}

// async: off the main thread. Checking that files exist can be slow (many
// files, a disconnected network share) and froze the UI on every list load.
#[tauri::command]
pub async fn get_clipboard_history(
    app: AppHandle,
    limit: i32,
    offset: i32,
    content_type: Option<String>,
    sort_mode: Option<String>,
    filter: Option<HistoryFilter>,
) -> AppResult<Vec<ClipboardEntry>> {
    super::blocking(move || {
        let state = app.state::<DbState>();
        let session = app.state::<SessionHistory>();
        let app_data = app.state::<AppDataDir>();
        let sort_mode = ClipboardSortMode::from_setting(sort_mode.as_deref());
        history_page(&app, &state, &session, &app_data, limit, offset, content_type, sort_mode, filter.as_ref())
    }).await
}

/// One page of history (database and session entries merged) in `sort_mode`.
pub fn history_page(
    _app: &AppHandle,
    state: &DbState,
    session: &SessionHistory,
    app_data: &AppDataDir,
    limit: i32,
    offset: i32,
    content_type: Option<String>,
    sort_mode: ClipboardSortMode,
    filter: Option<&HistoryFilter>,
) -> AppResult<Vec<ClipboardEntry>> {
    let data_dir = app_data.0.lock().unwrap().clone();
    if limit <= 0 {
        return Ok(Vec::new());
    }
    let mut history = crate::infrastructure::encryption::read_with_key(|| {
        let items = session.0.read().unwrap();
        if let Some(filter) = filter.filter(|f| f.active()) {
            return state.repo.search_page(None, limit, offset, false, false, content_type.as_deref(),
                items.iter().collect(), Some(filter));
        }
        #[cfg(debug_assertions)]
        let measured = if offset <= 0 {
            crate::app::history_diagnostics::with_measured_db_lock(
                _app, &state.repo.reader, "get_clipboard_history", |conn| {
                    state.repo.history_with_session_from(
                        conn, items.iter().collect(), limit, 0, content_type.as_deref(), sort_mode,
                    )
                },
            )
        } else {
            None
        };
        #[cfg(not(debug_assertions))]
        let measured = None;
        measured.unwrap_or_else(|| state.repo.history_with_session(
            items.iter().collect(),
            limit,
            offset.max(0),
            content_type.as_deref(),
            sort_mode,
        ))
    })?;
    for item in &mut history {
        prepare_list_item(item, &data_dir);
    }
    Ok(history)
}

pub(crate) fn prepare_list_item(item: &mut ClipboardEntry, data_dir: &std::path::Path) {
    validate_and_repair_external_media(item, data_dir);
    item.html_content = None;
    item.ocr_text = None;
    if crate::database::is_text_type(&item.content_type) {
        if item.content.len() > 2000 {
            if let Some((end, _)) = item.content.char_indices().nth(2000) {
                item.content.truncate(end);
                item.content.push_str("... [Truncated for speed]");
            }
        }
        if item.preview.is_empty() {
            item.preview = crate::services::clipboard::build_entry_preview(
                &item.content_type,
                &item.content,
                None,
            );
        }
    }
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct HistoryPromotion {
    pub previous: EntryIdentity,
    pub entry: ClipboardEntry,
}

pub(crate) fn publish_capture(
    entry: &ClipboardEntry, data_dir: &std::path::Path, removals: &[EntryIdentity],
    removed: impl Fn(EntryIdentity), updated: impl FnOnce(ClipboardEntry),
) {
    for identity in removals {
        removed(*identity);
    }
    let mut listed = entry.clone();
    prepare_list_item(&mut listed, data_dir);
    updated(listed);
    if removals.iter().any(|entry| entry.id < 0) {
        crate::services::storage_manager::request_preview_sweep();
    }
}

pub(crate) fn emit_history_entry(app: &AppHandle, mut entry: ClipboardEntry) {
    let directory = app.state::<AppDataDir>().0.lock().unwrap().clone();
    prepare_list_item(&mut entry, &directory);
    let _ = app.emit("clipboard-updated", entry);
}

pub(crate) fn current_history_entry(
    app: &AppHandle,
    identity: EntryIdentity,
) -> AppResult<Option<ClipboardEntry>> {
    if identity.id > 0 {
        let entry = app.state::<DbState>().repo.get_entry_by_id(identity.id)?;
        return Ok(entry.filter(|entry| identity.matches(entry)));
    }
    Ok(app.state::<SessionHistory>().0.read().unwrap().iter()
        .find(|entry| identity.matches(entry)).cloned())
}

#[tauri::command]
pub async fn get_clipboard_list_entry(app: AppHandle, id: i64, created_at: i64) -> AppResult<Option<ClipboardEntry>> {
    super::blocking(move || {
        let mut entry = crate::infrastructure::encryption::read_with_key(|| current_history_entry(&app, EntryIdentity { id, created_at }))?;
        if let Some(entry) = &mut entry {
            let directory = app.state::<AppDataDir>().0.lock().unwrap().clone();
            prepare_list_item(entry, &directory);
        }
        Ok(entry)
    }).await
}

#[cfg(test)]
fn sorted_page<T: Clone>(items: &mut Vec<&T>, offset: usize, limit: usize,
    compare: impl Fn(&T, &T) -> std::cmp::Ordering) -> Vec<T> {
    items.sort_by(|a, b| compare(a, b));
    items.iter().skip(offset).take(limit).map(|item| (*item).clone()).collect()
}

#[cfg(test)]
fn merged_history_page<'a>(
    session_items: impl Iterator<Item = &'a ClipboardEntry>,
    db_items: &'a [ClipboardEntry],
    offset: usize,
    limit: usize,
    sort_mode: ClipboardSortMode,
) -> Vec<ClipboardEntry> {
    let mut seen = HashSet::new();
    // Prefer database fields over any legacy in-memory copy. Deduplicate BEFORE
    // slicing so duplicate IDs cannot consume page slots or shift later pages.
    let mut candidates = db_items.iter().chain(session_items)
        .filter(|item| item.id == 0 || seen.insert(item.id))
        .collect();
    sorted_page(&mut candidates, offset, limit, |a, b| sort_mode.compare(a, b))
}

#[cfg(test)]
mod merged_page_tests {
    use super::{merged_history_page, sorted_page, ClipboardEntry, ClipboardSortMode};

    fn entry(id: i64, sort_at: i64, tags: &[&str]) -> ClipboardEntry {
        serde_json::from_value(serde_json::json!({
            "id": id, "content_type": "text", "content": "same content",
            "source_app": "Test", "timestamp": sort_at, "sort_at": sort_at,
            "preview": "same content", "is_pinned": false, "tags": tags,
        })).unwrap()
    }

    #[test]
    fn promoted_entry_appears_once_and_uses_database_tags() {
        let session = [entry(12, 30, &["old"]), entry(-1, 20, &[])];
        let database = [entry(12, 30, &["new"]), entry(13, 10, &[])];
        let first = merged_history_page(session.iter(), &database, 0, 2, ClipboardSortMode::Manual);
        assert_eq!(first.iter().map(|item| item.id).collect::<Vec<_>>(), vec![12, -1]);
        assert_eq!(first[0].tags, vec!["new"]);
        let next = merged_history_page(session.iter(), &database, 2, 2, ClipboardSortMode::Manual);
        assert_eq!(next.iter().map(|item| item.id).collect::<Vec<_>>(), vec![13]);
    }

    #[test]
    fn equal_content_with_different_ids_is_not_removed() {
        let session = [entry(-1, 20, &[])];
        let database = [entry(12, 30, &["tag"]), entry(13, 10, &[])];
        assert_eq!(merged_history_page(session.iter(), &database, 0, 10, ClipboardSortMode::Manual).len(), 3);
    }

    #[test]
    fn recent_picks_the_newest_copy_even_below_pins() {
        let mut pin = entry(5, 10, &[]);
        pin.is_pinned = true;
        pin.pinned_order = 1;
        let database = [pin.clone(), entry(6, 20, &[])];
        let session = [entry(-1, 15, &[])];
        let top = |db: &[ClipboardEntry]| {
            merged_history_page(session.iter(), db, 0, 1, ClipboardSortMode::Recent)[0].id
        };
        assert_eq!(top(&database), 6);
        // A pin copied again is the newest copy, so it is the one pasted.
        pin.sort_at = 30;
        assert_eq!(top(&[pin, entry(6, 20, &[])]), 5);
    }

    #[test]
    fn mixed_sources_are_sorted_before_pagination() {
        let session = [8, 3, 1];
        let database = [10, 9, 7, 6, 5, 4, 2];
        let mut candidates = session.iter().chain(database.iter()).collect();
        assert_eq!(sorted_page(&mut candidates, 0, 4, |a, b| b.cmp(a)), vec![10, 9, 8, 7]);
        assert_eq!(sorted_page(&mut candidates, 4, 4, |a, b| b.cmp(a)), vec![6, 5, 4, 3]);
        assert_eq!(sorted_page(&mut candidates, 8, 4, |a, b| b.cmp(a)), vec![2, 1]);
        assert!(sorted_page(&mut candidates, 10, 4, |a, b| b.cmp(a)).is_empty());
    }
}

#[cfg(test)]
mod delete_selection_tests;

// async: off the main thread. A search reads every row of a large history
// (0.1-0.2 s at 100k entries) and froze typing and scrolling meanwhile.
#[tauri::command]
pub async fn search_clipboard_history(
    app: AppHandle,
    search_term: String,
    limit: i32,
    offset: Option<i32>,
    tag_only: Option<bool>,
    note_only: Option<bool>,
    content_type: Option<String>,
    filter: Option<HistoryFilter>,
) -> AppResult<Vec<ClipboardEntry>> {
    super::blocking(move || {
        let state = app.state::<DbState>();
        let session = app.state::<SessionHistory>();
        let app_data = app.state::<AppDataDir>();
        let tag_only = tag_only.unwrap_or(false);
        let note_only = note_only.unwrap_or(false);
        let limit = limit.max(0);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let data_dir = app_data.0.lock().unwrap().clone();
        let mut history = crate::infrastructure::encryption::read_with_key(|| {
            let items = session.0.read().unwrap();
            state.repo.search_page(Some(&search_term), limit, offset.unwrap_or(0), tag_only, note_only,
                content_type.as_deref(), items.iter().collect(), filter.as_ref().filter(|f| f.active()))
        })?;
        for item in &mut history {
            prepare_list_item(item, &data_dir);
        }
        Ok(history)
    }).await
}

#[tauri::command]
pub async fn list_history_sources(app: AppHandle) -> AppResult<Vec<HistorySource>> {
    super::blocking(move || {
        let state = app.state::<DbState>();
        let session = app.state::<SessionHistory>();
        let sources = crate::infrastructure::encryption::read_with_key(|| {
            let items = session.0.read().unwrap();
            state.repo.history_sources(items.iter())
        })?;
        Ok(sources)
    }).await
}

fn history_error(error: AppError) -> AppError {
    if matches!(&error, AppError::Validation(code) if code == SELECTION_CHANGED || code == UNDO_EXPIRED) {
        return error;
    }
    crate::error!(">>> [HISTORY] {error}");
    AppError::Database("history_write_failed".into())
}

async fn delete_selection(
    app: AppHandle,
    selection: Option<Vec<ConfirmedEntry>>,
    single: Option<EntryIdentity>,
) -> AppResult<Option<PendingHistoryDeletion>> {
    let handle = app.clone();
    let deleted = super::blocking(move || {
        let db = handle.state::<DbState>();
        let session = handle.state::<SessionHistory>();
        let mut entries = session.0.write().unwrap();
        let conn = db.conn.lock().unwrap();
        delete_history(&conn, &mut entries, selection.as_deref())
    }).await.map_err(history_error)?;
    let Some(deleted) = deleted else { return Ok(None) };
    crate::services::storage_manager::wake_sweeper();
    paste_queue::remove_deleted_items(&app, |queued| deleted.identities.contains(&queued)).await;
    if let Some(identity) = single {
        let _ = app.emit("clipboard-removed", identity);
    } else {
        let _ = app.emit("clipboard-changed", ());
    }
    Ok(Some(deleted.pending))
}

#[tauri::command]
pub(crate) async fn delete_clipboard_entry(
    app_handle: AppHandle,
    id: i64,
    created_at: i64,
    is_pinned: Option<bool>,
) -> AppResult<Option<PendingHistoryDeletion>> {
    let _guard = PASTE_LOCK.lock().await;
    let is_pinned = match is_pinned {
        Some(value) => value,
        None => {
            let state = app_handle.state::<DbState>();
            let session = app_handle.state::<SessionHistory>();
            get_clipboard_entry_states(state, session, vec![id]).map_err(history_error)?
                .first().ok_or_else(|| AppError::Validation(SELECTION_CHANGED.into()))?.is_pinned
        }
    };
    let item = ConfirmedEntry { id, created_at, is_pinned };
    delete_selection(app_handle, Some(vec![item]), Some(item.identity())).await
}

#[tauri::command]
pub(crate) async fn delete_clipboard_entries(
    app_handle: AppHandle,
    items: Vec<ConfirmedEntry>,
) -> AppResult<Option<PendingHistoryDeletion>> {
    let _guard = PASTE_LOCK.lock().await;
    delete_selection(app_handle, Some(items), None).await
}

/// The current ID, capture time and pin state of entries that still exist,
/// so a selection that changed can be brought up to date.
#[tauri::command(async)]
pub fn get_clipboard_entry_states(
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    ids: Vec<i64>,
) -> AppResult<Vec<ConfirmedEntry>> {
    let mut states: Vec<ConfirmedEntry> = {
        let session_items = session.0.read().unwrap();
        ids.iter()
            .filter(|id| **id < 0)
            .filter_map(|id| session_items.iter().find(|entry| entry.id == *id))
            .map(|entry| ConfirmedEntry {
                id: entry.id,
                created_at: entry.created_at,
                is_pinned: entry.is_pinned,
            })
            .collect()
    };
    let stored: Vec<i64> = ids.into_iter().filter(|id| *id > 0).collect();
    states.extend(state.repo.entry_states(&stored).map_err(AppError::Database)?);
    Ok(states)
}

#[tauri::command]
pub(crate) async fn clear_clipboard_history(app_handle: AppHandle) -> AppResult<Option<PendingHistoryDeletion>> {
    let _guard = PASTE_LOCK.lock().await;
    delete_selection(app_handle, None, None).await
}

#[tauri::command(async)]
pub(crate) fn get_pending_history_deletion(state: State<'_, DbState>) -> AppResult<Option<PendingHistoryDeletion>> {
    pending_deletion(&state.conn.lock().unwrap()).map_err(history_error)
}

#[tauri::command]
pub(crate) async fn undo_history_deletion(app: AppHandle, undo_id: Option<i64>) -> AppResult<RestoredHistory> {
    let _guard = PASTE_LOCK.lock().await;
    let handle = app.clone();
    let restored = super::blocking(move || {
        let db = handle.state::<DbState>();
        let session = handle.state::<SessionHistory>();
        let mut entries = session.0.write().unwrap();
        let conn = db.conn.lock().unwrap();
        undo_deletion(&db.repo, &conn, &mut entries, undo_id)
    }).await.map_err(history_error)?;
    let _ = app.emit("clipboard-restored", &restored.identities);
    crate::services::storage_manager::after_history_deletion(&app);
    Ok(restored)
}

#[tauri::command]
pub async fn get_clipboard_content(
    app: AppHandle,
    id: i64,
    created_at: Option<i64>,
) -> AppResult<String> {
    super::blocking(move || {
        let state = app.state::<DbState>();
        let session = app.state::<SessionHistory>();
        if id <= 0 {
            let session_items = session.inner().0.read().unwrap();
            if let Some(item) = session_items.iter().find(|item| {
                item.id == id && created_at.is_none_or(|expected| item.created_at == expected)
            }) {
                return Ok(item.content.clone());
            }
        }

        crate::infrastructure::encryption::read_with_key(|| state.repo.get_entry_content_at(id, created_at))
            .map_err(AppError::from)?
            .ok_or_else(|| AppError::Validation("Entry not found".to_string()))
    }).await
}



