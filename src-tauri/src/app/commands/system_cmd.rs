use crate::app_state::AppDataDir;
use crate::error::{AppError, AppResult};
use crate::infrastructure::macos_api::login_item::{self, LoginItemAccess};
use crate::infrastructure::macos_api::permissions::{self, ClipboardAccess, PermissionPage, PermissionRequest, PermissionStatus};
use serde_json;
use tauri::{AppHandle, Manager, State};

fn open_path_in_file_manager(path: &std::path::Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::Validation(format!(
            "Directory does not exist: {}",
            path.to_string_lossy()
        )));
    }

    use std::process::Command;

    #[cfg(target_os = "macos")]
    {
        let reveal = Command::new("open")
            .arg("-R")
            .arg(path)
            .output()
            .map_err(|e| AppError::Internal(format!("Failed to open folder: {}", e)))?;
        if reveal.status.success() {
            return Ok(());
        }

        let fallback = Command::new("open")
            .arg(path)
            .output()
            .map_err(|e| AppError::Internal(format!("Failed to open folder: {}", e)))?;
        if fallback.status.success() {
            return Ok(());
        }

        let stderr = String::from_utf8_lossy(&reveal.stderr).trim().to_string();
        let fallback_stderr = String::from_utf8_lossy(&fallback.stderr).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !fallback_stderr.is_empty() {
            fallback_stderr
        } else {
            "Unknown Finder error".to_string()
        };

        return Err(AppError::Internal(format!(
            "Failed to open folder: {}",
            detail
        )));
    }

    // explorer.exe exits with 1 even when the folder opened, so its exit code
    // reported every success as a failure. ShellExecute says whether it worked.

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let output = Command::new("xdg-open")
            .arg(path)
            .output()
            .map_err(|e| AppError::Internal(format!("Failed to open folder: {}", e)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                "xdg-open returned a non-zero exit status".to_string()
            } else {
                stderr
            };
            return Err(AppError::Internal(format!(
                "Failed to open folder: {}",
                detail
            )));
        }
        return Ok(());
    }
}

#[tauri::command]
pub async fn scan_installed_apps() -> AppResult<Vec<serde_json::Value>> {
    tauri::async_runtime::spawn_blocking(crate::infrastructure::macos_api::apps::scan_installed_apps)
        .await.map_err(|error| AppError::Internal(error.to_string()))
}

#[tauri::command]
pub async fn get_system_default_app(content_type: String) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || crate::infrastructure::macos_api::apps::get_system_default_app(&content_type))
        .await.map_err(|error| AppError::Internal(error.to_string()))
}

#[tauri::command]
pub async fn get_associated_apps(extension: String) -> AppResult<Vec<serde_json::Value>> {
    tauri::async_runtime::spawn_blocking(move || crate::infrastructure::macos_api::apps::get_associated_apps(&extension))
        .await.map_err(|error| AppError::Internal(error.to_string()))
}

#[tauri::command]
pub async fn canonicalize_app_paths(paths: Vec<String>) -> AppResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || paths
        .iter()
        .map(|path| crate::infrastructure::app_path::normalize_app_path(path).into_owned())
        .collect())
        .await.map_err(|error| AppError::Internal(error.to_string()))
}

pub(crate) fn icon_cache_dir(app: &AppHandle) -> AppResult<std::path::PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(diagnostics) = app.try_state::<crate::app::history_diagnostics::Diagnostics>() {
        return Ok(diagnostics.root.join("cache/icons-v1"));
    }
    Ok(app.path().app_cache_dir()?.join("icons-v1"))
}

async fn load_icon(app: AppHandle, path: String, executable: bool) -> AppResult<Option<String>> {
    static ICON_REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let cache = icon_cache_dir(&app)?;
    let permit = ICON_REQUESTS.acquire().await.map_err(|error| AppError::Internal(error.to_string()))?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        use crate::infrastructure::macos_api::apps::{get_executable_icon, get_file_icon};
        if executable {
            get_executable_icon(&path, &cache)
        } else {
            get_file_icon(&path, &cache)
        }.map_err(AppError::Internal)
    }).await.map_err(|error| AppError::Internal(error.to_string()))?
}

#[tauri::command]
pub async fn get_executable_icon(app: AppHandle, executable_path: String) -> AppResult<Option<String>> {
    load_icon(app, executable_path, true).await
}

#[tauri::command]
pub async fn get_file_icon(app: AppHandle, file_path: String) -> AppResult<Option<String>> {
    load_icon(app, file_path, false).await
}

#[tauri::command]
pub fn get_data_path(state: State<'_, AppDataDir>) -> AppResult<String> {
    let path = state.0.lock().unwrap();
    Ok(path.to_string_lossy().to_string())
}


#[tauri::command]
pub async fn open_folder(path: String) -> AppResult<()> {
    super::blocking(move || open_path_in_file_manager(std::path::Path::new(&path))).await
}




#[tauri::command(async)]
pub(crate) fn toggle_autostart(
    app: AppHandle,
    access: State<'_, LoginItemAccess>,
    enabled: bool,
) -> AppResult<()> {
    let home = app.path().home_dir()?;
    let result = access.with_items(&home, &app.config().identifier, |conn, home, identity| {
        login_item::set_launch_at_login(conn, home, identity, enabled)
    });
    if matches!(&result, Err(AppError::Internal(error)) if error == login_item::APPROVAL_REQUIRED) {
        app.run_on_main_thread(login_item::open_settings)?;
    }
    result
}

#[tauri::command(async)]
pub(crate) fn is_autostart_enabled(
    app: AppHandle,
    access: State<'_, LoginItemAccess>,
) -> AppResult<bool> {
    let home = app.path().home_dir()?;
    access.with_items(&home, &app.config().identifier, |conn, home, identity| {
        login_item::launch_at_login(conn, home, identity)
    })
}

fn launch_after_exit(pid: u32, replacement: &std::path::Path) -> std::process::Command {
    // Wait for the old database connections and singleton socket to close.
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; shift; exec "$@""#, "dewclip-relaunch"])
        .arg(pid.to_string())
        .arg(replacement)
        .stdin(std::process::Stdio::null());
    command
}

#[tauri::command(async)]
pub fn relaunch(app: AppHandle) -> AppResult<()> {
    launch_after_exit(std::process::id(), &std::env::current_exe()?).spawn()?;
    if app.try_state::<crate::database::DbState>().is_some() {
        crate::app::system::request_app_exit(&app);
    } else {
        crate::app::system::ALLOW_APP_EXIT.store(true, std::sync::atomic::Ordering::SeqCst);
        app.exit(0);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn set_data_path(app_handle: AppHandle, new_path: String) -> AppResult<()> {
    if crate::app::setup::portable_data_dir().is_some() {
        return Err(AppError::Validation(
            "data_directory_portable".to_string(),
        ));
    }
    let source = app_handle.state::<AppDataDir>().0.lock().unwrap().clone();
    let config = crate::app::setup::default_app_data_dir(app_handle.path())?;
    crate::app::data_directory::request_move(&config, &source, std::path::Path::new(new_path.trim()))
        .map_err(AppError::from)
}

#[tauri::command(async)]
pub fn check_macos_permissions() -> PermissionStatus {
    permissions::permission_status()
}

#[tauri::command(async)]
pub fn check_clipboard_access(app: AppHandle) -> ClipboardAccess {
    let access = permissions::clipboard_access();
    crate::app::tray::update_clipboard_access(&app, access);
    access
}

#[tauri::command]
pub async fn request_macos_permissions(
    app_handle: AppHandle,
) -> AppResult<PermissionRequest> {
    super::blocking(move || Ok(permissions::request_accessibility_permission(
        &app_handle.config().identifier,
    ))).await
}

#[tauri::command(async)]
pub fn get_macos_accessibility_binary_path() -> String {
    #[cfg(target_os = "macos")]
    {
        return std::env::current_exe()
            .ok()
            .and_then(|path| path.into_os_string().into_string().ok())
            .unwrap_or_else(|| "dewclip".to_string());
    }
}

#[tauri::command]
pub async fn open_macos_accessibility_settings() -> AppResult<()> {
    super::blocking(open_accessibility_settings).await
}

fn open_accessibility_settings() -> AppResult<()> {
    open_privacy_settings(accessibility_urls(PermissionPage::current()))
}

fn accessibility_urls(page: PermissionPage) -> &'static [&'static str] {
    const MODERN: &str = "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility";
    const CLASSIC: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
    const PRIVACY: &str = "x-apple.systempreferences:com.apple.preference.security";
    if page == PermissionPage::ProtectionOverride {
        &[CLASSIC, MODERN, PRIVACY]
    } else {
        &[MODERN, CLASSIC, PRIVACY]
    }
}

const PASTEBOARD_URLS: &[&str] = &[
    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Pasteboard",
    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension",
];

#[tauri::command]
pub async fn open_macos_pasteboard_settings() -> AppResult<()> {
    super::blocking(|| open_privacy_settings(PASTEBOARD_URLS)).await
}

fn open_privacy_settings(urls: &[&str]) -> AppResult<()> {
    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        for url in urls {
            if Command::new("open")
                .arg(url)
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return Ok(());
            }
        }
        if Command::new("open")
            .args(["-b", "com.apple.systempreferences"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return Ok(());
        }
        return Err(AppError::Internal("accessibility_settings_failed".into()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasteboard_settings_fall_back_to_privacy_and_security() {
        let [page, privacy] = super::PASTEBOARD_URLS else { panic!("missing privacy settings link") };
        assert!(privacy.ends_with("PrivacySecurity.extension"));
        assert_eq!(*page, format!("{privacy}?Privacy_Pasteboard"));
    }

    #[test]
    fn protection_override_uses_the_classic_privacy_link_first() {
        use crate::infrastructure::macos_api::permissions::PermissionPage::*;
        assert!(super::accessibility_urls(ProtectionOverride)[0].contains("preference.security?Privacy_Accessibility"));
        for page in [Accessibility, DeviceControl] {
            assert!(super::accessibility_urls(page)[0].contains("PrivacySecurity.extension?Privacy_Accessibility"));
        }
    }

    #[test]
    fn launcher_waits_until_the_original_process_has_exited() {
        let folder = std::env::temp_dir().join(format!("dewclip-launch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let marker = folder.join("launched");
        let mut original = std::process::Command::new("/bin/sleep").arg("0.25").spawn().unwrap();
        let mut replacement = super::launch_after_exit(original.id(), std::path::Path::new("/usr/bin/touch"))
            .arg(&marker).spawn().unwrap();
        assert!(!marker.exists());
        assert!(original.wait().unwrap().success());
        assert!(replacement.wait().unwrap().success());
        assert!(marker.is_file());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
