use crate::app_state::{AppDataDir, SessionHistory};
use crate::services::{clipboard_ops::PASTE_LOCK, paste_queue};
use crate::database::DbState;
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::clipboard_repo::{
    matches_type, ClipboardRepository, ClipboardSortMode, ConfirmedEntry, SqliteClipboardRepository,
    SELECTION_CHANGED,
};
use crate::infrastructure::repository::tag_repo::TagRepository;
use crate::services::clipboard::entry_matches_search;
use std::collections::{HashSet, VecDeque};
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
#[tauri::command(async)]
pub fn get_clipboard_history(
    app: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data: State<'_, AppDataDir>,
    limit: i32,
    offset: i32,
    content_type: Option<String>,
    sort_mode: Option<String>,
) -> AppResult<Vec<ClipboardEntry>> {
    let sort_mode = ClipboardSortMode::from_setting(sort_mode.as_deref());
    history_page(&app, &state, &session, &app_data, limit, offset, content_type, sort_mode)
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
) -> AppResult<Vec<ClipboardEntry>> {
    let data_dir = app_data.0.lock().unwrap().clone();
    if limit <= 0 {
        return Ok(Vec::new());
    }
    let mut history = {
        let items = session.0.lock().unwrap();
        #[cfg(debug_assertions)]
        let measured = if offset <= 0 {
            crate::app::history_diagnostics::with_measured_db_lock(
                _app, &state.conn, "get_clipboard_history", |conn| {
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
        ))?
    };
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
        if let Some((end, _)) = item.content.char_indices().nth(2000) {
            item.content.truncate(end);
            item.content.push_str("... [Truncated for speed]");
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
    Ok(app.state::<SessionHistory>().0.lock().unwrap().iter()
        .find(|entry| identity.matches(entry)).cloned())
}

#[tauri::command(async)]
pub fn get_clipboard_list_entry(app: AppHandle, id: i64, created_at: i64) -> AppResult<Option<ClipboardEntry>> {
    let mut entry = current_history_entry(&app, EntryIdentity { id, created_at })?;
    if let Some(entry) = &mut entry {
        let directory = app.state::<AppDataDir>().0.lock().unwrap().clone();
        prepare_list_item(entry, &directory);
    }
    Ok(entry)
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
#[tauri::command(async)]
pub fn search_clipboard_history(
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data: State<'_, AppDataDir>,
    search_term: String,
    limit: i32,
    tag_only: Option<bool>,
    note_only: Option<bool>,
    content_type: Option<String>,
) -> AppResult<Vec<ClipboardEntry>> {
    let tag_only = tag_only.unwrap_or(false);
    let note_only = note_only.unwrap_or(false);
    let limit = limit.max(0);
    if limit == 0 {
        return Ok(Vec::new());
    }
    let data_dir = app_data.0.lock().unwrap().clone();
    let mut history = state.repo.search_filtered(
        &search_term,
        limit,
        tag_only,
        note_only,
        content_type.as_deref(),
    )?;

    {
        let items = session.0.lock().unwrap();
        let needle = search_term.trim().to_lowercase();
        let mut ids: HashSet<i64> = history.iter().map(|item| item.id).collect();
        let mut matches: Vec<_> = items
            .iter()
            .filter(|item| matches_type(item, content_type.as_deref()))
            .filter(|item| entry_matches_search(item, &search_term, tag_only, note_only))
            .collect();
        matches.sort_by(|a, b| ClipboardSortMode::Recent.compare(a, b));
        history.extend(
            matches
                .into_iter()
                .filter(|item| item.id == 0 || ids.insert(item.id))
                .take(limit as usize)
                .map(|item| {
                    let mut result = item.clone();
                    result.ocr_match = item.content_type == "image"
                        && !needle.is_empty()
                        && !tag_only
                        && !note_only
                        && item
                            .ocr_text
                            .as_deref()
                            .is_some_and(|text| text.to_lowercase().contains(&needle));
                    result
                }),
        );
    }
    history.sort_by(|a, b| ClipboardSortMode::Recent.compare(a, b));
    history.truncate(limit as usize);
    for item in &mut history {
        prepare_list_item(item, &data_dir);
    }
    Ok(history)
}

// async for the same reason: deleting an image looks for other references
// to its file across the whole history.
#[tauri::command]
pub async fn delete_clipboard_entry(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data: State<'_, AppDataDir>,
    id: i64,
    created_at: i64,
    is_pinned: Option<bool>,
) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    let identity = EntryIdentity { id, created_at };
    let data_dir = app_data.0.lock().unwrap().clone();
    if let Some(is_pinned) = is_pinned {
        let item = ConfirmedEntry { id, created_at, is_pinned };
        delete_selection(&state.repo, &mut session.0.lock().unwrap(), &[item], &data_dir)?;
    } else {
        if id > 0 && !state.repo.delete_if_current(identity, Some(&data_dir))? {
            return Err(AppError::Validation(SELECTION_CHANGED.into()));
        }
        let mut items = session.0.lock().unwrap();
        let before = items.len();
        items.retain(|item| !identity.matches(item));
        if id <= 0 && items.len() == before {
            return Err(AppError::Validation(SELECTION_CHANGED.into()));
        }
    }
    paste_queue::remove_deleted_items(&app_handle, |queued| queued == identity).await;
    crate::services::clipboard::sweep_session_files(&app_handle);
    let _ = app_handle.emit("clipboard-removed", identity);
    Ok(())
}

/// Deletes a confirmed selection as one change. Database rows go in one
/// transaction; session entries are removed only after it committed, so a
/// failure leaves everything (rows, session entries, files) in place.
pub(crate) fn delete_selection(
    repo: &SqliteClipboardRepository,
    session: &mut VecDeque<ClipboardEntry>,
    items: &[ConfirmedEntry],
    data_dir: &std::path::Path,
) -> AppResult<usize> {
    let mut seen = HashSet::new();
    let items: Vec<ConfirmedEntry> = items
        .iter()
        .filter(|item| item.id != 0 && seen.insert(item.id))
        .copied()
        .collect();
    let changed = || AppError::Validation(SELECTION_CHANGED.to_string());
    for item in items.iter().filter(|item| item.id < 0) {
        let current = session.iter().find(|entry| entry.id == item.id).ok_or_else(changed)?;
        if current.created_at != item.created_at || current.is_pinned != item.is_pinned {
            return Err(changed());
        }
    }
    let stored: Vec<ConfirmedEntry> = items.iter().filter(|item| item.id > 0).copied().collect();
    let mut deleted = if stored.is_empty() {
        0
    } else {
        repo.delete_confirmed(&stored, Some(data_dir)).map_err(|error| {
            if error == SELECTION_CHANGED {
                changed()
            } else {
                AppError::Database(error)
            }
        })?
    };
    let session_entries = |items: &VecDeque<ClipboardEntry>| items.iter().filter(|entry| entry.id < 0).count();
    let before = session_entries(session);
    // Positive IDs too: a legacy in-memory copy of a stored entry goes with it.
    let identities: HashSet<_> = items.iter().map(ConfirmedEntry::identity).collect();
    session.retain(|entry| !identities.contains(&EntryIdentity::from_entry(entry)));
    deleted += before - session_entries(session);
    Ok(deleted)
}

/// 批量删除. `items` is the selection frozen when the user confirmed; any entry
/// that changed since (deleted, its ID reused, pinned or unpinned) fails the
/// whole call with `selection_changed`. Returns how many entries were deleted.
#[tauri::command]
pub async fn delete_clipboard_entries(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data: State<'_, AppDataDir>,
    items: Vec<ConfirmedEntry>,
) -> AppResult<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let _guard = PASTE_LOCK.lock().await;
    let data_dir = app_data.0.lock().unwrap().clone();
    let deleted = {
        let mut session_items = session.0.lock().unwrap();
        delete_selection(&state.repo, &mut session_items, &items, &data_dir)?
    };
    {
        let identities: HashSet<_> = items.iter().map(ConfirmedEntry::identity).collect();
        paste_queue::remove_deleted_items(&app_handle, |queued| identities.contains(&queued)).await;
    }
    crate::services::clipboard::sweep_session_files(&app_handle);
    let _ = app_handle.emit("clipboard-changed", ());
    Ok(deleted)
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
        let session_items = session.0.lock().unwrap();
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

// async: clearing a large history takes seconds.
#[tauri::command]
pub async fn clear_clipboard_history(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data: State<'_, AppDataDir>,
) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    let data_dir = app_data.0.lock().unwrap().clone();
    state.repo.clear(Some(&data_dir))?;
    {
        let mut session_items = session.inner().0.lock().unwrap();
        session_items.retain(|item| item.is_pinned || !item.tags.is_empty());
    }
    crate::services::clipboard::sweep_session_files(&app_handle);
    let _ = app_handle.emit("clipboard-changed", ());
    paste_queue::prune_deleted_items(&app_handle).await
}

#[tauri::command(async)]
pub fn get_tag_items(state: State<'_, DbState>, tag: String) -> AppResult<Vec<ClipboardEntry>> {
    let mut history = state
        .tag_repo
        .get_entries_by_tag(&tag)
        .map_err(AppError::from)?;

    for item in &mut history {
        if (item.content_type == "text"
            || item.content_type == "code"
            || item.content_type == "url"
            || item.content_type == "rich_text")
            && item.content.chars().count() > 50000
        {
            item.content = format!(
                "{}... [Content Truncated]",
                item.content.chars().take(50000).collect::<String>()
            );
        }
    }

    Ok(history)
}

#[tauri::command]
pub fn get_all_tags_info(
    state: State<'_, DbState>,
) -> AppResult<std::collections::HashMap<String, i32>> {
    state.tag_repo.get_all_with_counts().map_err(AppError::from)
}

#[tauri::command]
pub fn rename_tag_globally(
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    old_name: String,
    new_name: String,
) -> AppResult<()> {
    {
        let mut session_items = session.inner().0.lock().unwrap();
        for item in session_items.iter_mut() {
            for tag in item.tags.iter_mut() {
                if *tag == old_name {
                    *tag = new_name.clone();
                }
            }
            item.tags.sort();
            item.tags.dedup();
        }
    }

    state
        .tag_repo
        .rename(&old_name, &new_name)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn delete_tag_from_all(
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    tag_name: String,
) -> AppResult<()> {
    // Deleting a tag removes it from entries; the entries themselves stay.
    {
        let mut session_items = session.inner().0.lock().unwrap();
        for item in session_items.iter_mut() {
            item.tags.retain(|tag| tag != &tag_name);
        }
    }

    state
        .tag_repo
        .delete_globally(&tag_name)
        .map_err(AppError::from)
}

#[tauri::command]
pub fn create_new_tag(state: State<'_, DbState>, tag_name: String) -> AppResult<()> {
    state.tag_repo.create(&tag_name).map_err(AppError::from)
}

#[tauri::command]
pub fn get_clipboard_content(
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    id: i64,
    created_at: Option<i64>,
) -> AppResult<String> {
    if id <= 0 {
        let session_items = session.inner().0.lock().unwrap();
        if let Some(item) = session_items.iter().find(|item| {
            item.id == id && created_at.is_none_or(|expected| item.created_at == expected)
        }) {
            return Ok(item.content.clone());
        }
    }

    state
        .repo
        .get_entry_content_at(id, created_at)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::Validation("Entry not found".to_string()))
}



