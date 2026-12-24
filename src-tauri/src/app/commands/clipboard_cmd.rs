use crate::app_state::{AppDataDir, SessionHistory};
use crate::database::{self, DbState};
use crate::domain::models::EntryIdentity;
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, SELECTION_CHANGED};
use tauri::{AppHandle, Emitter, Manager, State};

fn truncate_chars_with_suffix(text: &str, max_chars: usize, suffix: &str) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let cut = text
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len());
    let mut out = String::with_capacity(cut + suffix.len());
    out.push_str(&text[..cut]);
    out.push_str(suffix);
    out
}

#[tauri::command]
pub async fn toggle_clipboard_pin(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    app_data_dir: State<'_, AppDataDir>,
    id: i64,
    created_at: i64,
    is_pinned: bool,
) -> AppResult<()> {
    let _guard = crate::services::clipboard_ops::PASTE_LOCK.lock().await;
    let identity = EntryIdentity { id, created_at };
    let data_dir = app_data_dir.0.lock().unwrap().clone();
    let (mut entry, persisted) = {
        let _attachments = database::ATTACHMENT_WRITERS.read().unwrap();
        let mut session_items = session.0.write().unwrap();
        let conn = state.conn.lock().unwrap();
        if id > 0 {
            if !state.repo.set_pin_if_current_with_conn(&conn, identity, is_pinned)? {
                return Err(AppError::Validation(SELECTION_CHANGED.into()));
            }
            let saved = state.repo.get_entry_by_id_with_conn(&conn, id)?
                .filter(|entry| identity.matches(entry))
                .ok_or_else(|| AppError::Validation(SELECTION_CHANGED.into()))?;
            session_items.retain(|item| !identity.matches(item));
            (saved, None)
        } else {
            let item = session_items.iter_mut().find(|item| identity.matches(item))
                .ok_or_else(|| AppError::Validation(SELECTION_CHANGED.into()))?;
            if is_pinned {
                let saved = pin_session_entry(&state.repo, &conn, &data_dir, item)?;
                let stored_identity = EntryIdentity::from_entry(&saved);
                session_items.retain(|item| !identity.matches(item));
                (saved, Some(stored_identity))
            } else {
                item.is_pinned = false;
                (item.clone(), None)
            }
        }
    };
    if persisted.is_some() {
        super::thumbnail_cmd::sweep_session_previews(&app_handle, false);
        super::history_cmd::prepare_list_item(&mut entry, &data_dir);
        let _ = app_handle.emit("clipboard-promoted", super::history_cmd::HistoryPromotion {
            previous: identity, entry,
        });
    } else {
        super::history_cmd::emit_history_entry(&app_handle, entry);
    }
    crate::services::paste_queue::reconcile_history(&app_handle, identity, persisted, &[]).await;
    Ok(())
}

fn pin_session_entry(
    repo: &crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository,
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    item: &database::ClipboardEntry,
) -> AppResult<database::ClipboardEntry> {
    let mut entry = item.clone();
    entry.is_pinned = true;
    entry.pinned_order = conn.query_row(
        "SELECT COALESCE(MAX(pinned_order), 0) + 1 FROM clipboard_history WHERE is_pinned = 1",
        [], |row| row.get(0),
    )?;
    if entry.created_at == 0 {
        entry.created_at = entry.timestamp;
    }
    entry.session_copied_at = Some(item.session_copied_at.unwrap_or(item.timestamp));
    entry.sort_at = chrono::Utc::now().timestamp_millis();
    entry.timestamp = entry.sort_at;
    let id = repo.save_with_conn(conn, &entry, Some(data_dir), None)?;
    repo.get_entry_by_id_with_conn(conn, id)?
        .ok_or_else(|| AppError::Internal("Pinned entry is missing".into()))
}



#[tauri::command]
pub async fn add_manual_item(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    content: String,
    content_type: String,
    tags: Vec<String>,
) -> AppResult<i64> {
    let preview = truncate_chars_with_suffix(&content, 200, "...");
    let timestamp = chrono::Utc::now().timestamp_millis();

    let entry = database::ClipboardEntry {
        id: 0,
        content_type,
        content,
        html_content: None,
        source_app: "Manual".to_string(),
        source_app_path: None,
        note: String::new(),
        ocr_text: None,
        ocr_match: false,
        session_copied_at: None,
        matched_copy: None,
        match_excerpt: None,
        timestamp,
        created_at: timestamp,
        last_used_at: 0,
        sort_at: timestamp,
        preview,
        is_pinned: false,
        tags,
        use_count: 0,
        is_external: false,
        pinned_order: 0,
        file_preview_exists: true,
        image_width: None,
        image_height: None,
    };

    let app_data_dir = app_handle.state::<AppDataDir>();
    let data_dir = app_data_dir.0.lock().unwrap().clone();
    let new_id = state.repo.save(&entry, Some(&data_dir))?;
    if let Some(saved) = state.repo.get_entry_by_id(new_id)?.filter(|entry| entry.created_at == timestamp) {
        super::history_cmd::emit_history_entry(&app_handle, saved);
    }
    Ok(new_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
    use std::sync::{Arc, Mutex};

    #[test]
    fn pin_after_an_in_place_crop_reads_back_the_watched_dimensions() {
        let root = std::env::temp_dir().join(format!("dewclip-pin-in-place-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("original.png");
        image::RgbImage::new(32, 16).save(&path).unwrap();
        let mut entry: database::ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": -1, "content": path, "content_type": "image", "source_app": "Finder",
            "timestamp": 40, "created_at": 35, "preview": "Image", "is_pinned": false,
            "is_external": true, "image_width": 32, "image_height": 16, "ocr_text": "old"
        })).unwrap();
        image::open(&path).unwrap().crop_imm(0, 0, 8, 16).save(&path).unwrap();
        crate::services::content_handler::touch_session_file_preview(&mut entry, &path, true, 41);
        let conn = Arc::new(Mutex::new(database::init_db(":memory:").unwrap()));
        let repo = SqliteClipboardRepository::new(conn.clone());
        let pinned = pin_session_entry(&repo, &conn.lock().unwrap(), &root, &entry).unwrap();
        let stored = repo.get_entry_by_id(pinned.id).unwrap().unwrap();
        assert_eq!((stored.image_width, stored.image_height), (Some(8), Some(16)));
        assert_eq!(stored.ocr_text, None);
        std::fs::write(&path, []).unwrap();
        crate::services::content_handler::touch_session_file_preview(&mut entry, &path, true, 42);
        assert_eq!((entry.image_width, entry.image_height), (None, None));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pinning_a_session_image_returns_its_stored_identity_and_attachment() {
        let root = std::env::temp_dir().join(format!("dewclip-pin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        crate::app::data_directory::prepare_session(&root).unwrap();
        let path = crate::app::data_directory::session_storage_root(&root).join("attachments/shot.png");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::new(32, 16).save(&path).unwrap();
        let mut entry: database::ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": -1, "content": path, "content_type": "image", "source_app": "Preview",
            "timestamp": 40, "created_at": 35, "sort_at": 40, "preview": "Image",
            "is_pinned": false, "is_external": true, "image_width": 32, "image_height": 16,
        })).unwrap();
        let conn = Arc::new(Mutex::new(database::init_db(":memory:").unwrap()));
        let repo = SqliteClipboardRepository::new(conn.clone());
        entry.session_copied_at = Some(86_400_040);
        let stored = pin_session_entry(&repo, &conn.lock().unwrap(), &root, &entry).unwrap();
        assert_eq!(conn.lock().unwrap().query_row(
            "SELECT count(*),min(copied_at),max(copied_at) FROM history_copies", [],
            |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,i64>(2)?)),
        ).unwrap(), (2,35,86_400_040));
        assert!(stored.id > 0 && stored.is_pinned);
        assert_eq!(stored.created_at, entry.created_at);
        assert_eq!((stored.image_width, stored.image_height), (Some(32), Some(16)));
        assert!(std::path::Path::new(&stored.content).starts_with(root.join("attachments")));
        assert_eq!(std::fs::read(&stored.content).unwrap(), std::fs::read(&entry.content).unwrap());
        let listed = repo.get_history(10, 0, Some("image")).unwrap();
        assert_eq!(EntryIdentity::from_entry(&listed[0]), EntryIdentity::from_entry(&stored));
        let crop = path.with_file_name("cropped.png");
        image::RgbImage::new(8, 16).save(&crop).unwrap();
        crate::services::content_handler::update_session_content(&mut entry, crop.to_str().unwrap().into(), "crop");
        let cropped = pin_session_entry(&repo, &conn.lock().unwrap(), &root, &entry).unwrap();
        assert_eq!((cropped.image_width, cropped.image_height), (Some(8), Some(16)));
        assert_eq!(image::image_dimensions(cropped.content).unwrap(), (8, 16));
        let (named, _) = database::copy_named_image(&crop, path.parent().unwrap(), None).unwrap();
        entry.content = named.to_str().unwrap().into();
        let promoted = pin_session_entry(&repo, &conn.lock().unwrap(), &root, &entry).unwrap();
        assert!(std::path::Path::new(&promoted.content).starts_with(root.join("attachments")));
        assert_eq!(std::path::Path::new(&promoted.content).file_name(), crop.file_name());
        std::fs::remove_file(named).unwrap();
        assert!(pin_session_entry(&repo, &conn.lock().unwrap(), &root, &entry).unwrap_err().to_string().contains("attachment_copy_failed"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tauri::command]
pub async fn update_item_content(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    id: i64,
    created_at: i64,
    new_content: String,
) -> AppResult<()> {
    let preview = truncate_chars_with_suffix(&new_content, 500, "...");
    let identity = EntryIdentity { id, created_at };
    let data_dir = app_handle.state::<AppDataDir>().0.lock().unwrap().clone();
    if id > 0 && !state.repo.update_entry_content_if_current(id, created_at, &new_content, &preview, Some(&data_dir))? {
        return Err(AppError::Validation(SELECTION_CHANGED.into()));
    }

    {
        let mut session_items = session.inner().0.write().unwrap();
        if let Some(item) = session_items.iter_mut().find(|item| identity.matches(item)) {
            item.content = new_content.clone();
            item.preview = preview.clone();
            // Edited as plain text: the old rich format no longer matches.
            item.html_content = None;
            if item.content_type == "rich_text" {
                item.content_type = "text".to_string();
            }
        } else if id <= 0 {
            return Err(AppError::Validation(SELECTION_CHANGED.into()));
        }
    }

    if let Some(entry) = super::history_cmd::current_history_entry(&app_handle, identity)? {
        super::history_cmd::emit_history_entry(&app_handle, entry);
    }
    Ok(())
}
