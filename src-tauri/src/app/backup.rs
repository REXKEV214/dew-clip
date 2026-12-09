mod archive;
mod database;
#[cfg(test)]
mod tests;

use crate::app_state::AppDataDir;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_fs::FsExt;
use tempfile::TempDir;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
fn failure(code: &'static str) -> Box<dyn Error + Send + Sync> {
    code.into()
}
const DB: &str = "clipboard.db";
const ARCHIVE_ROOT: &str = "/DewClip-backup";
pub(super) const SCHEMA_VERSION: i64 = 21;
const REQUEST: &str = ".dewclip-restore-request";
const READY: &str = ".dewclip-restore-ready";
const CANCELLED: &str = ".dewclip-restore-cancelled";

fn safe_relative(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', '\0'])
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
        && Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    app_version: String,
    schema_version: i64,
    exported_at: String,
    history: BTreeMap<String, i64>,
    favorites: BTreeMap<String, i64>,
    skipped_encrypted: i64,
}

#[derive(Default)]
pub(crate) struct RestoreState(Mutex<Option<TempDir>>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreInfo {
    safety_copy: PathBuf,
    manifest: Manifest,
}

fn command_error(err: Box<dyn Error + Send + Sync>, default: &'static str) -> String {
    match err.to_string().as_str() {
        code @ ("backup_schema"
        | "backup_space"
        | "backup_media"
        | "backup_destination"
        | "backup_mount_root"
        | "backup_busy"
        | "backup_protected_media") => code.into(),
        _ => default.into(),
    }
}

async fn run_backup_command<T: Send + 'static>(
    default: &'static str,
    work: impl FnOnce() -> std::result::Result<T, String> + Send + 'static,
) -> std::result::Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await
        .map_err(|_| default.to_owned())?
}

#[tauri::command]
pub(crate) async fn export_backup(app: AppHandle, target: PathBuf) -> std::result::Result<Manifest, String> {
    run_backup_command("backup_export_failed", move || {
        if !target.is_absolute() || !app.fs_scope().is_allowed(&target) {
            return Err("backup_destination".into());
        }
        let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
        archive::export(&root, &target).map_err(|e| command_error(e, "backup_export_failed"))
    }).await
}

#[tauri::command]
pub(crate) async fn inspect_backup(app: AppHandle, source: PathBuf) -> std::result::Result<RestoreInfo, String> {
    run_backup_command("backup_invalid", move || {
        if !source.is_absolute() || !app.fs_scope().is_allowed(&source) {
            return Err("backup_invalid".into());
        }
        let state = app.state::<RestoreState>();
        let mut slot = state.0.try_lock().map_err(|_| "backup_busy")?;
        let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
        let (stage, manifest) = archive::prepare(&root, &source).map_err(|e| command_error(e, "backup_invalid"))?;
        let safety_copy = stage.path().to_owned();
        *slot = Some(stage);
        Ok(RestoreInfo { safety_copy, manifest })
    }).await
}

#[tauri::command]
pub(crate) async fn cancel_backup_restore(app: AppHandle, safety_copy: PathBuf) -> std::result::Result<(), String> {
    run_backup_command("backup_restore_failed", move || {
        let state = app.state::<RestoreState>();
        let mut slot = state.0.lock().unwrap();
        if slot.as_ref().is_some_and(|stage| stage.path() == safety_copy) {
            slot.take();
        }
        Ok(())
    }).await
}

fn schedule(root: &Path, stage: &Path) -> Result<()> {
    let name = stage
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| failure("backup_invalid"))?;
    if stage.canonicalize()?.parent() != root.canonicalize()?.parent()
        || !name.starts_with("DewClip-before-restore-")
        || root.join(REQUEST).exists()
    {
        return Err(failure("backup_invalid"));
    }
    super::data_directory::atomic_write(&stage.join(READY), name.as_bytes())?;
    super::data_directory::atomic_write(&root.join(REQUEST), name.as_bytes())?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn restore_backup(app: AppHandle, safety_copy: PathBuf) -> std::result::Result<(), String> {
    run_backup_command("backup_restore_failed", move || {
        let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
        let state = app.state::<RestoreState>();
        let mut slot = state.0.lock().unwrap();
        if !slot.as_ref().is_some_and(|stage| stage.path() == safety_copy) {
            return Err("backup_invalid".into());
        }
        schedule(&root, &safety_copy).map_err(|_| "backup_restore_failed")?;
        if super::commands::relaunch(app.clone()).is_err() {
            fs::remove_file(root.join(REQUEST)).map_err(|_| "backup_restore_failed")?;
            return Err("backup_restore_failed".into());
        }
        let _ = slot.take().unwrap().keep();
        Ok(())
    }).await
}

#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let (a, b) = (
        CString::new(a.as_os_str().as_bytes())?,
        CString::new(b.as_os_str().as_bytes())?,
    );
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn exchange(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn marker(path: PathBuf) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(name) => Ok(Some(name)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn safety_name(name: &str) -> bool {
    safe_relative(name) && !name.contains('/') && name.starts_with("DewClip-before-restore-")
}

// Run before the logger, SQLite, or any attachment writer opens the directory.
// The atomic exchange leaves either the complete old or complete new tree active.
pub(super) fn apply_requested(root: &Path) -> Result<Option<PathBuf>> {
    let actual_root = root.canonicalize()?;
    if let Some(name) = marker(root.join(READY))? {
        if safety_name(&name) {
            let safety = actual_root.with_file_name(&name);
            if safety != actual_root
                && marker(safety.join(REQUEST))?.as_deref() == Some(name.as_str())
            {
                return Ok(Some(safety));
            }
        }
    }
    let Some(name) = marker(root.join(REQUEST))? else {
        return Ok(None);
    };
    if !safety_name(&name) {
        return Err(failure("backup_invalid"));
    }
    let stage = actual_root.with_file_name(&name);
    if actual_root == stage {
        return Ok(None);
    }
    if !fs::symlink_metadata(&stage)?.is_dir() || fs::read_to_string(stage.join(READY))? != name {
        return Err(failure("backup_invalid"));
    }
    database::merge_local(&stage, root)?;
    for item in ["master.key", "master.key.dpapi", ".dewclip-data-directory"] {
        let source = root.join(item);
        match fs::symlink_metadata(&source) {
            Ok(meta) if meta.is_file() => {
                fs::copy(source, stage.join(item))?;
            }
            Ok(_) => return Err(failure("backup_restore_failed")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    exchange(&actual_root, &stage)?;
    Ok(Some(stage))
}

pub(super) fn dismiss_request(root: &Path) -> std::io::Result<()> {
    fs::remove_file(root.join(REQUEST))
}

pub(super) fn request_rollback(safety: &Path) -> std::io::Result<()> {
    fs::rename(safety.join(REQUEST), safety.join(CANCELLED))
}

pub(super) fn complete_rollback(root: &Path) -> std::io::Result<bool> {
    let Some(name) = marker(root.join(READY))? else {
        return Ok(false);
    };
    if !safety_name(&name) {
        return Ok(false);
    }
    let root = root.canonicalize()?;
    let safety = root.with_file_name(&name);
    if marker(safety.join(CANCELLED))?.as_deref() != Some(name.as_str()) {
        return Ok(false);
    }
    exchange(&root, &safety)?;
    fs::remove_file(root.join(CANCELLED))?;
    Ok(true)
}

pub(super) fn finish(root: &Path, safety: &Path) {
    for path in [root.join(READY), safety.join(REQUEST)] {
        if let Err(e) = fs::remove_file(path) {
            crate::error!("Restore marker cleanup: {e}");
        }
    }
}
