use super::history_cmd::current_history_entry;
use crate::app_state::{AppDataDir, SessionHistory};
use crate::database::DbState;
use rusqlite::{Connection, OptionalExtension};
use crate::database::resolve_entry_file_path;
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::error::{AppError, AppResult};
use base64::Engine;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_fs::FsExt;

fn history_image(app: &AppHandle, id: i64, created_at: i64) -> AppResult<ClipboardEntry> {
    crate::infrastructure::encryption::read_with_key(|| current_history_entry(app, EntryIdentity { id, created_at }))?
        .filter(|entry| entry.content_type == "image")
        .ok_or_else(|| AppError::Validation("content_unavailable".into()))
}

fn stored_image_text(conn: &Connection, id: i64, created_at: i64) -> AppResult<Option<String>> {
    Ok(conn.query_row(
        "SELECT ocr_text FROM clipboard_history WHERE id = ?1 AND created_at = ?2 AND content_type = 'image'",
        (id, created_at), |row| row.get::<_, Option<String>>(0),
    ).optional()?.flatten())
}

#[tauri::command(async)]
pub fn get_image_preview_text(state: State<'_, DbState>, session: State<'_, SessionHistory>, id: i64, created_at: i64) -> AppResult<Option<String>> {
    if id > 0 {
        return stored_image_text(&state.repo.reader.lock().unwrap(), id, created_at);
    }
    Ok(session.0.read().unwrap().iter()
        .find(|item| item.id == id && item.created_at == created_at && item.content_type == "image")
        .and_then(|item| item.ocr_text.clone()))
}

fn export_image(content: &str, directory: &Path, target: &Path) -> AppResult<()> {
    let failed = || AppError::Validation("image_export_failed".into());
    let mut output = tempfile::NamedTempFile::new_in(target.parent().ok_or_else(failed)?)
        .map_err(|_| failed())?;
    if content.starts_with("data:image/") {
        let (_, encoded) = content.split_once(";base64,").ok_or_else(failed)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| failed())?;
        output.write_all(&bytes).map_err(|_| failed())?;
    } else {
        let path = resolve_entry_file_path(content, directory)
            .ok_or_else(|| AppError::Validation("file_missing".into()))?;
        let mut source = std::fs::File::open(path).map_err(|_| failed())?;
        std::io::copy(&mut source, &mut output).map_err(|_| failed())?;
    }
    output.persist(target).map_err(|_| failed())?;
    Ok(())
}

#[tauri::command]
pub async fn save_history_image(app: AppHandle, id: i64, created_at: i64, target: PathBuf) -> AppResult<()> {
    super::blocking(move || {
        if !target.is_absolute() || !app.fs_scope().is_allowed(&target) {
            return Err(AppError::Validation("image_export_failed".into()));
        }
        let entry = history_image(&app, id, created_at)?;
        let directory = app.state::<AppDataDir>().0.lock().unwrap().clone();
        export_image(&entry.content, &directory, &target)
    }).await
}

fn validate_reveal_paths(paths: &[PathBuf]) -> AppResult<()> {
    if paths.is_empty() || !paths.iter().all(|path| path.is_absolute() && path.exists()) {
        return Err(AppError::Validation("file_missing".into()));
    }
    Ok(())
}

#[tauri::command(async)]
pub fn reveal_local_files(paths: Vec<PathBuf>) -> AppResult<()> {
    validate_reveal_paths(&paths)?;
    tauri_plugin_opener::reveal_items_in_dir(paths)
        .map_err(|_| AppError::Validation("reveal_failed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_preview_reads_only_the_requested_capture_text() {
        let conn = crate::database::init_db(":memory:").unwrap();
        conn.execute("INSERT INTO clipboard_history
            (content_type, content, source_app, timestamp, created_at, preview, ocr_text)
            VALUES ('image', '/test.png', 'Finder', 1, 1, '', '文字')", []).unwrap();
        let id = conn.last_insert_rowid();
        assert_eq!(stored_image_text(&conn, id, 1).unwrap().as_deref(), Some("文字"));
        assert_eq!(stored_image_text(&conn, id, 2).unwrap(), None);
    }

    #[test]
    fn file_and_inline_image_exports_preserve_original_bytes_and_failed_exports_keep_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        let output = dir.path().join("copy.png");
        let png = include_bytes!("../../../icons/tray-icon.png");
        std::fs::write(&source, png).unwrap();
        export_image(source.to_str().unwrap(), dir.path(), &output).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), png.as_slice());
        let url = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
        export_image(&url, dir.path(), &output).unwrap();
        assert!(export_image("data:image/png;base64,?", dir.path(), &output).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), png.as_slice());
        assert!(validate_reveal_paths(&[source, output]).is_ok());
        assert!(validate_reveal_paths(&[dir.path().join("missing")]).is_err());
    }
}
