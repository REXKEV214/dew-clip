use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{App, AppHandle, Manager};

use crate::app::appearance::{self, AppearancePreference};
#[cfg(debug_assertions)]
use crate::app::history_diagnostics::Diagnostics;
use crate::app::window_manager::{maybe_open_devtools, toggle_window};
use crate::app_state::{AppDataDir, PasteQueue, SessionHistory, SettingsState};
use crate::database::{self, DbState};
use crate::global_state::*;
use crate::info;
#[cfg(target_os = "macos")]
use crate::infrastructure::macos_api::login_item::LoginItemAccess;
use crate::infrastructure::macos_api::window::{self as panel, WindowPinMode, PIN_MODE_KEY};
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use crate::infrastructure::repository::settings_repo::{
    SettingsRepository, SqliteSettingsRepository,
};
use crate::infrastructure::repository::tag_repo::SqliteTagRepository;
use crate::services::sensitive_align::spawn_sensitive_alignment;
use crate::services::updater;

#[cfg(target_os = "macos")]
fn register_macos_wake_handler(app_handle: AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
    use objc2_foundation::NSNotification;
    use std::ptr::NonNull;
    use std::time::Duration;

    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let clock_app = app_handle.clone();
    let clock_handler = RcBlock::new(move |_notification: NonNull<NSNotification>| {
        updater::schedule_changed(&clock_app);
    });
    let wake_handler = RcBlock::new(move |_notification: NonNull<NSNotification>| {
        let appearance_handle = app_handle.clone();
        if let Err(error) = app_handle.run_on_main_thread(move || {
            appearance::refresh_system_theme(&appearance_handle);
        }) {
            crate::error!("[appearance] Could not schedule appearance refresh after wake: {error}");
        }
        let pause_handle = app_handle.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::services::recording_pause::check_expired_pause(&pause_handle);
        });
        updater::check_after_wake(app_handle.clone());
        tauri::async_runtime::spawn(crate::services::paste_queue::check_idle_after_wake(app_handle.clone()));
        let app_handle = app_handle.clone();
        std::thread::spawn(move || {
            // macOS may need a short moment to restore Carbon event hotkeys after wake.
            std::thread::sleep(Duration::from_millis(750));
            let main_thread_handle = app_handle.clone();
            let _ = app_handle.run_on_main_thread(move || {
                match crate::app::commands::sync_registered_hotkeys(&main_thread_handle) {
                    Ok(()) => info!(">>> [HOTKEY] Re-registered shortcuts after macOS wake"),
                    Err(error) => {
                        crate::error!(">>> [HOTKEY] Wake re-registration failed: {error}")
                    }
                }
            });
        });
    });

    // NSNotificationCenter owns the returned observer for the process lifetime.
    unsafe {
        let clock = objc2_foundation::NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(objc2_foundation::NSSystemClockDidChangeNotification), None, None, &clock_handler,
        );
        let _ = objc2::rc::Retained::into_raw(clock);
        let observer = center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            None,
            &wake_handler,
        );
        let _ = objc2::rc::Retained::into_raw(observer);
    }
}

/// A pinned panel never becomes key on click (so it doesn't steal typing from
/// the app being pasted into), which means the page often can't see Esc. This
/// watches key presses meant for other apps and closes the pinned window on
/// Esc. When the panel is key, the page's own Esc handler does the same.
#[cfg(target_os = "macos")]
fn register_macos_pinned_escape_monitor(app_handle: AppHandle) {
    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask};
    use std::ptr::NonNull;

    const KEY_ESCAPE: u16 = 53;
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
        let key = unsafe { event.as_ref().keyCode() };
        if key == KEY_ESCAPE
            && panel::is_clipboard_panel_visible()
            && panel::responds_to_global_escape(&app_handle)
        {
            let _ = crate::app::window_manager::escape_window_cmd(app_handle.clone());
        }
    });
    // Lives as long as the process; the monitor object is deliberately leaked.
    if let Some(monitor) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) {
        let _ = objc2::rc::Retained::into_raw(monitor);
    }
}

pub(crate) fn system_language_is_chinese() -> bool {
    objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .is_some_and(|lang| lang.to_string().to_ascii_lowercase().starts_with("zh"))
}

pub fn init(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let mut restored = None;
    let result = initialize_app(app, &mut restored);
    if let Some((root, safety)) = restored {
        if result.is_ok() {
            super::backup::finish(&root, &safety);
            super::storage_recovery::restore_finished(app.handle(), &safety);
        } else {
            super::backup::request_rollback(&safety)?;
            // A fresh process performs the exchange after all SQLite handles close.
            super::commands::relaunch(app.handle().clone())?;
            return Ok(());
        }
    }
    result
}

fn initialize_app(
    app: &mut App,
    restored: &mut Option<(std::path::PathBuf, std::path::PathBuf)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let app_handle = app.handle().clone();
    #[cfg(debug_assertions)]
    let diagnostics = app_handle.try_state::<Diagnostics>();
    #[cfg(debug_assertions)]
    if diagnostics.is_some() {
        Diagnostics::observe_shows(&app_handle);
    }

    #[cfg(target_os = "macos")]
    register_macos_pinned_escape_monitor(app_handle.clone());
    #[cfg(target_os = "macos")]
    panel::start_window_tracking();

    // Initialize GLOBAL_APP_HANDLE
    let _ = GLOBAL_APP_HANDLE.set(app_handle.clone());

    let (app_dir, update_cache) = initialize_storage(
        app,
        restored,
        #[cfg(debug_assertions)]
        diagnostics.as_deref(),
    ).map_err(super::storage_recovery::StorageError::from)?;
    let db_path = app_dir.join("clipboard.db");
    let conn = open_history_database(
        &db_path,
        #[cfg(debug_assertions)]
        diagnostics.as_deref(),
    ).map_err(super::storage_recovery::StorageError::from)?;

    let conn_arc = std::sync::Arc::new(std::sync::Mutex::new(conn));
    let settings_repo = SqliteSettingsRepository::new(conn_arc.clone());

    // 4. Avoid stale persisted pin state causing unexpected always-on-top behavior.
    let _ = settings_repo.set("app.window_pinned", "false");

    let settings = load_settings(&settings_repo)?;

    // 5. App State Management
    crate::app::commands::thumbnail_cmd::init_thumbnail_cache(app.handle());
    crate::app::data_directory::prepare_session(&app_dir)?;
    setup_state(app, conn_arc.clone(), &settings, app_dir.clone())
        .map_err(super::storage_recovery::StorageError::from)?;
    #[cfg(target_os = "macos")]
    app.manage(LoginItemAccess::new(
        &app.config().identifier,
        db_path,
    ));
    #[cfg(debug_assertions)]
    let lock_start = std::time::Instant::now();
    let conn = conn_arc.lock().unwrap();
    #[cfg(debug_assertions)]
    let lock_wait = lock_start.elapsed();
    let result = updater::UpdateState::read_settings(app.package_info().version.clone(), &conn, update_cache);
    drop(conn);
    #[cfg(debug_assertions)]
    if let Some(probe) = &diagnostics {
        probe.record_startup_lock(lock_wait);
    }
    let (update_state, startup_verification) = result?;
    app.manage(update_state);

    crate::services::recording_pause::initialize(app.handle(), &settings_repo);

    start_window_and_services(
        app, &settings, startup_verification,
        #[cfg(debug_assertions)]
        diagnostics.as_deref(),
    )?;
    crate::infrastructure::repository::history_search_index::start(&conn_arc);
    Ok(())
}

fn initialize_storage(
    app: &App,
    restored: &mut Option<(std::path::PathBuf, std::path::PathBuf)>,
    #[cfg(debug_assertions)] diagnostics: Option<&Diagnostics>,
) -> Result<(std::path::PathBuf, updater::UpdateCache), Box<dyn std::error::Error>> {
    let regular_storage_paths = || -> Result<_, Box<dyn std::error::Error>> {
        Ok((
            resolve_data_dir(app)?,
            update_cache_path(
                app.path().app_cache_dir()?,
                cfg!(all(target_os = "macos", debug_assertions)),
            ),
        ))
    };
    #[cfg(debug_assertions)]
    let (mut app_dir, cache_dir) = match diagnostics {
        Some(diagnostics) => (diagnostics.root.clone(), diagnostics.root.join("cache/updates")),
        None => regular_storage_paths()?,
    };
    #[cfg(not(debug_assertions))]
    let (mut app_dir, cache_dir) = regular_storage_paths()?;
    if super::backup::complete_rollback(&app_dir)? {
        super::storage_recovery::restore_failed(app.handle());
    }
    match super::backup::apply_requested(&app_dir) {
        Ok(Some(safety)) => *restored = Some((app_dir.clone(), safety)),
        Ok(None) => {}
        Err(error) => {
            super::storage_recovery::restore_failed(app.handle());
            if let Err(e) = super::backup::dismiss_request(&app_dir) {
                if e.kind() != std::io::ErrorKind::NotFound { return Err(e.into()); }
            }
            crate::error!("Restore failed before exchange: {error}");
        }
    }
    let mut update_cache = updater::UpdateCache::new(cache_dir);
    update_cache.exclude_data_dir(&app_dir);

    // 2. Logger Initialization
    crate::logger::init(app_dir.join("dewclip.log"));
    info!(">>> [STARTUP] DewClip starting up...");

    // 2b. Local-at-rest encryption (AES-GCM + OS key store)
    crate::infrastructure::encryption::init(&app_dir);

    let requested_move_root = || {
        #[cfg(debug_assertions)]
        if diagnostics.is_some() {
            return Ok(None);
        }
        if portable_data_dir().is_some() {
            return Ok(None);
        }
        default_app_data_dir(app.path()).map(Some)
    };
    if let Some(default) = requested_move_root()? {
        match crate::app::data_directory::apply_requested_move(&default, &app_dir) {
            Ok(Some(path)) => {
                app_dir = path;
                update_cache.exclude_data_dir(&app_dir);
                crate::infrastructure::encryption::init(&app_dir);
                crate::logger::init(app_dir.join("dewclip.log"));
            }
            Ok(None) => {}
            Err(error) => {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                crate::error!(">>> [STARTUP] {error}");
                app.dialog().message(crate::app::data_directory::localized_directory_error(&error, system_language_is_chinese())).kind(MessageDialogKind::Error).show(|_| {});
            }
        }
    }
    Ok((app_dir, update_cache))
}

fn open_history_database(
    db_path: &std::path::Path,
    #[cfg(debug_assertions)] diagnostics: Option<&Diagnostics>,
) -> Result<rusqlite::Connection, Box<dyn std::error::Error>> {
    let db_path_str = db_path.to_string_lossy();
    let conn = database::init_db(&db_path_str).map_err(|e| {
        let err_msg = format!("无法打开记录存储。\n详情：{}", e);
        eprintln!("DewClip Startup Error: {}", err_msg);
        e
    })?;
    #[cfg(debug_assertions)]
    let conn = {
        let mut conn = conn;
        if let Some(diagnostics) = diagnostics {
            diagnostics.prepare_db(&mut conn)?;
        }
        conn
    };

    Ok(conn)
}

fn start_window_and_services(
    app: &mut App,
    settings: &StartupSettings,
    startup_verification: updater::StartupVerification,
    #[cfg(debug_assertions)] diagnostics: Option<&Diagnostics>,
) -> Result<(), Box<dyn std::error::Error>> {
    let app_handle = app.handle().clone();
    // 6. App Visibility
    apply_initial_dock_visibility(app, settings);

    // 7. Window Initialization (Pinned/Focus)
    appearance::init(&app_handle, settings.appearance);
    setup_main_window(app, settings)?;
    #[cfg(debug_assertions)]
    let start_services_normally = diagnostics.is_none();
    #[cfg(not(debug_assertions))]
    let start_services_normally = true;
    crate::app::tray::setup_tray(app, settings.hide_tray_icon)?;
    crate::services::clipboard::start_session_file_sweeper(app_handle.clone());
    spawn_sensitive_alignment(app_handle.clone());
    if start_services_normally {
        start_services(app, settings, app_handle.clone());
    }

    updater::verify_on_startup(app_handle.clone(), startup_verification, start_services_normally);
    if start_services_normally {
        #[cfg(target_os = "macos")]
        register_macos_wake_handler(app_handle.clone());
        updater::start_scheduler(app_handle, settings.first_open);
    }

    Ok(())
}

pub(crate) fn default_app_data_dir<R: tauri::Runtime>(
    paths: &tauri::path::PathResolver<R>,
) -> tauri::Result<std::path::PathBuf> {
    Ok(isolate_debug_directory(
        paths.app_data_dir()?,
        cfg!(all(target_os = "macos", debug_assertions)),
    ))
}

fn update_cache_path(cache: std::path::PathBuf, macos_debug: bool) -> std::path::PathBuf {
    isolate_debug_directory(cache, macos_debug).join("updates")
}

// macOS 调试构建与正式版使用不同的缓存和数据目录。
fn isolate_debug_directory(dir: std::path::PathBuf, macos_debug: bool) -> std::path::PathBuf {
    if !macos_debug {
        return dir;
    }
    match dir.file_name().and_then(|name| name.to_str()) {
        Some(name) if name.ends_with(".dev") => dir,
        name => dir.with_file_name(format!("{}.dev", name.unwrap_or("io.github.rexkev214.dewclip"))),
    }
}

fn resolve_data_dir(app: &App) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    if let Some(portable_data) = portable_data_dir() {
        return Ok(super::storage_recovery::portable_location(&default_app_data_dir(app.path())?, &portable_data)?);
    }
    let app_dir = crate::app::data_directory::startup_directory(&default_app_data_dir(app.path())?)
        .map_err(std::io::Error::other)?;

    // Cleanup temp files
    std::thread::spawn(|| {
        let temp_dir = std::env::temp_dir();
        if let Ok(entries) = std::fs::read_dir(&temp_dir) {
            for entry in entries.flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    // Remove clipboard temp files left by earlier runs.
                    if ["DewClip_Clip_", "DewClip_IMG_", "DewClip_GIF_"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
                    {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    });

    Ok(app_dir)
}

#[cfg(test)]
mod data_dir_tests {
    use super::{isolate_debug_directory, update_cache_path};

    #[test]
    fn debug_and_release_default_data_directories_are_separate() {
        let base = std::env::temp_dir();
        let release = base.join("io.github.rexkev214.dewclip");
        let dev = base.join("io.github.rexkev214.dewclip.dev");
        assert_eq!(isolate_debug_directory(release.clone(), false), release);
        assert_eq!(isolate_debug_directory(release, true), dev);
        assert_eq!(isolate_debug_directory(dev.clone(), true), dev);
        assert_eq!(
            isolate_debug_directory(std::path::PathBuf::new(), true),
            std::path::PathBuf::from("io.github.rexkev214.dewclip.dev")
        );
    }

    #[test]
    fn macos_debug_update_cache_maps_both_bundle_identifiers_to_dev() {
        let base = std::env::temp_dir();
        let release = base.join("io.github.rexkev214.dewclip");
        let dev = base.join("io.github.rexkev214.dewclip.dev");
        assert_eq!(update_cache_path(release.clone(), false), release.join("updates"));
        assert_eq!(update_cache_path(release, true), dev.join("updates"));
        assert_eq!(update_cache_path(dev.clone(), true), dev.join("updates"));
    }
}

/// Portable mode: a `data` folder next to the executable holds the data, and
/// always wins over a data folder chosen in settings.
pub(crate) fn portable_data_dir() -> Option<std::path::PathBuf> {
    let exe_path = std::env::current_exe().ok()?;
    let portable_data = exe_path.parent()?.join("data");
    portable_data.is_dir().then_some(portable_data)
}




pub struct StartupSettings {
    pub language: String,
    pub persistent: bool,
    pub history_retention_days: u64,
    pub storage_limit_mb: u64,
    pub download_remote_images: bool,
    pub update_check_enabled: bool,
    pub remote_image_max_bytes: u64,
    pub silent_start: bool,
    pub delete_after_paste: bool,
    pub cleanup_rules: String,
    pub app_cleanup_policies: String,
    pub sequential_hotkey: String,
    pub hide_tray_icon: bool,
    pub hide_dock_icon: bool,
    pub window_pinned: bool,
    pub window_width: Option<f64>,
    pub window_height: Option<f64>,
    pub main_hotkey: String,
    pub window_position_mode: String,
    pub last_position: String,
    pub fixed_position: String,
    pub window_pin_mode: WindowPinMode,
    /// No window has been shown yet: a new user, or settings just restored.
    pub first_open: bool,
    pub appearance: AppearancePreference,
    pub glass_level: u64,
    pub capsule_enabled: bool,
    pub capsule_style: String,
    pub capsule_duration_ms: u64,
}

pub(crate) fn load_settings(repo: &SqliteSettingsRepository) -> rusqlite::Result<StartupSettings> {
    let values = repo.app_settings()?;
    let get = |key: &str, default: &str| -> String {
        values.get(key).cloned()
            .unwrap_or_else(|| default.to_string())
    };
    let flag = |key: &str, default: bool| -> bool {
        match values.get(key) {
            Some(v) => v == "true",
            None => default,
        }
    };
    let size = |key: &str| -> Option<f64> {
        values.get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    Ok(StartupSettings {
        language: get("app.language", ""),
        persistent: get("app.persistent", "true") != "false",
        history_retention_days: get("app.history_retention_days", "0").parse().unwrap_or(0),
        storage_limit_mb: get("app.storage_limit_mb", "0").parse().unwrap_or(0),
        download_remote_images: flag("app.download_remote_images", true),
        update_check_enabled: flag(updater::ENABLED_KEY, true),
        remote_image_max_bytes: crate::database::remote_image_max_bytes(&get("app.remote_image_max_mb", "8")),
        silent_start: flag("app.silent_start", false),
        delete_after_paste: flag("app.delete_after_paste", false),
        cleanup_rules: get("app.cleanup_rules", ""),
        app_cleanup_policies: get("app.app_cleanup_policies", "[]"),
        sequential_hotkey: get("app.sequential_hotkey", "Alt+V"),
        hide_tray_icon: flag("app.hide_tray_icon", false),
        hide_dock_icon: flag("app.hide_dock_icon", false),
        window_pinned: flag("app.window_pinned", false),
        last_position: get(crate::app::window_positions::LAST_KEY, ""),
        fixed_position: get(crate::app::window_positions::FIXED_KEY, ""),
        window_width: size("app.window_logical_width"),
        window_height: size("app.window_logical_height"),
        main_hotkey: get("app.hotkey", crate::database::DEFAULT_WAKE_HOTKEY),
        first_open: !flag(updater::ONBOARDING_DONE_KEY, false),
        window_position_mode: crate::app::window_manager::normalize_position_mode(&get(
            "app.window_position_mode",
            "follow_mouse",
        ))
        .to_string(),
        window_pin_mode: WindowPinMode::from_setting(&get(PIN_MODE_KEY, "always_on_top")),
        appearance: AppearancePreference::from_setting(&get(appearance::SETTING_KEY, "system")),
        glass_level: get("app.glass_level", "35")
            .parse::<u64>()
            .map(|v| v.min(100))
            .unwrap_or(35),
        capsule_enabled: flag(crate::app::capsule::ENABLED_KEY, true),
        capsule_style: crate::app::capsule::normalize_style(&get(
            crate::app::capsule::STYLE_KEY,
            crate::app::capsule::STYLE_GLASS,
        ))
        .to_string(),
        capsule_duration_ms: crate::app::capsule::normalize_duration(&get(
            crate::app::capsule::DURATION_KEY,
            "",
        )),
    })
}

fn setup_state(
    app: &App,
    conn_arc: std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>,
    s: &StartupSettings,
    app_dir: std::path::PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = SqliteClipboardRepository::with_reader(conn_arc.clone(), &app_dir.join("clipboard.db"))?;
    let settings_repo = SqliteSettingsRepository::new(conn_arc.clone());
    let tag_repo = SqliteTagRepository::new(conn_arc.clone());
    app.manage(crate::app::window_positions::WindowPositions::new(
        &s.last_position, &s.fixed_position, SqliteSettingsRepository::new(conn_arc.clone()),
    ));
    app.manage(DbState {
        conn: conn_arc,
        repo,
        settings_repo,
        tag_repo,
    });

    app.manage(settings_state_from(s));

    app.manage(SessionHistory(std::sync::RwLock::new(
        std::collections::VecDeque::new(),
    )));
    app.manage(AppDataDir(std::sync::Mutex::new(app_dir)));
    app.manage(PasteQueue::default());
    Ok(())
}

pub(crate) fn settings_state_from(s: &StartupSettings) -> SettingsState {
    let mut cleanup = crate::services::clipboard::CaptureCleanup::default();
    cleanup.set_global(&s.cleanup_rules);
    cleanup.set_apps(&s.app_cleanup_policies);
    SettingsState {
        language: std::sync::Mutex::new(s.language.clone()),
        persistent: AtomicBool::new(s.persistent),
        history_retention_days: AtomicU64::new(s.history_retention_days),
        storage_limit_mb: AtomicU64::new(s.storage_limit_mb),
        download_remote_images: AtomicBool::new(s.download_remote_images),
        update_check_enabled: AtomicBool::new(s.update_check_enabled),
        remote_image_max_bytes: AtomicU64::new(s.remote_image_max_bytes),
        capture_files: AtomicBool::new(true),
        capture_rich_text: AtomicBool::new(true),
        silent_start: AtomicBool::new(s.silent_start),
        delete_after_paste: AtomicBool::new(s.delete_after_paste),
        cleanup: std::sync::Mutex::new(cleanup),
        sequential_paste_hotkey: std::sync::Mutex::new(s.sequential_hotkey.clone()),
        hide_tray_icon: AtomicBool::new(s.hide_tray_icon),
        hide_dock_icon: AtomicBool::new(s.hide_dock_icon),
        main_hotkey: std::sync::Mutex::new(s.main_hotkey.clone()),
        window_position_mode: std::sync::Mutex::new(s.window_position_mode.clone()),
        window_pin_mode: std::sync::Mutex::new(s.window_pin_mode),
        appearance: std::sync::Mutex::new(s.appearance),
        glass_level: AtomicU64::new(s.glass_level),
        capsule_enabled: AtomicBool::new(s.capsule_enabled),
        capsule_style: std::sync::Mutex::new(s.capsule_style.clone()),
        capsule_duration_ms: AtomicU64::new(s.capsule_duration_ms),
    }
}

#[cfg(target_os = "macos")]
fn apply_initial_dock_visibility(app: &mut App, s: &StartupSettings) {
    let _ = app.set_dock_visibility(!s.hide_dock_icon);
}


/// Configure macOS Space / fullscreen overlay behavior for the main window.
#[cfg(target_os = "macos")]
fn set_window_all_spaces(window: &tauri::WebviewWindow) {
    crate::infrastructure::macos_api::window::configure_overlay_space_behavior(window);
}











fn setup_main_window(app: &App, s: &StartupSettings) -> Result<(), Box<dyn std::error::Error>> {
    let effective_pinned = s.window_pinned;
    WINDOW_PINNED.store(effective_pinned, Ordering::Relaxed);

    let mut config = app.config().app.windows.iter().find(|window| window.label == "main")
        .expect("Missing main window configuration").clone();
    if let (Some(width), Some(height)) = (s.window_width, s.window_height) {
        if width >= 300.0 && height >= 300.0 {
            config.width = width;
            config.height = height;
        }
    }
    let builder = tauri::WebviewWindowBuilder::from_config(app, &config)?;
    #[cfg(debug_assertions)]
    let builder = if app.try_state::<Diagnostics>().is_some() {
        builder
            .incognito(true)
            .devtools(true)
            .initialization_script("window.__DEWCLIP_HISTORY_DIAGNOSTICS__ = true;")
    } else {
        builder
    };
    let window = builder.build()?;
    // Space flags before panel conversion.
    set_window_all_spaces(&window);

    // Handle silent start
    let args: Vec<String> = std::env::args().collect();
    let is_autostart =
        args.contains(&"--autostart".to_string()) || args.contains(&"--minimized".to_string());
    let should_show_main = !is_autostart && !s.silent_start;

    if let Err(err) = crate::infrastructure::macos_api::window::setup_clipboard_panel(&window) {
        eprintln!("[macos-overlay] setup_clipboard_panel failed: {err}");
    }
    crate::app::window_manager::apply_window_vibrancy(app.handle(), &window);

    if should_show_main {
        if s.first_open {
            crate::app::window_manager::position_window_centered(&window);
        } else {
            crate::app::window_manager::position_window_for_show(&app.handle().clone(), &window);
        }
        crate::infrastructure::macos_api::window::configure_overlay_space_behavior(&window);
        if !panel::show_clipboard_panel(app.handle()) {
            appearance::refresh_system_theme(app.handle());
            window.show()?;
            let _ = window.set_focus();
        }
        maybe_open_devtools(&window);
    }
    Ok(())
}

fn start_services(app: &App, s: &StartupSettings, app_handle: AppHandle) {
    crate::services::clipboard::start_clipboard_monitor(app_handle.clone());

    #[cfg(target_os = "macos")]
    {
        let app = app.handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            let start = || app.state::<LoginItemAccess>().with_items(
                &app.path().home_dir()?, &app.config().identifier, |_, _, _| Ok(()),
            );
            if let Err(error) = start() {
                crate::error!("[autostart] Could not start login item reconciliation: {error}");
            }
        });
    }
    // Register initial hotkey
    let hotkey_str = s.main_hotkey.clone();
    {
        let mut guard = HOTKEY_STRING.lock().unwrap();
        *guard = hotkey_str.clone();
    }
    if let Err(error) = crate::app::commands::sync_registered_hotkeys(&app_handle) {
        crate::error!(">>> [HOTKEY] Initial registration failed: {error}");
    }

}


pub fn handle_global_shortcut(
    app: &AppHandle,
    shortcut: &tauri_plugin_global_shortcut::Shortcut,
    state: tauri_plugin_global_shortcut::ShortcutState,
) {
    use crate::app::commands::hotkey_cmd::parse_shortcut;
    use tauri_plugin_global_shortcut::ShortcutState;
    let settings = app.state::<SettingsState>();

    let main = parse_shortcut(&settings.main_hotkey.lock().unwrap());
    if main.as_ref() == Some(shortcut) {
        if state == ShortcutState::Pressed {
            toggle_window(app);
        }
    } else if state == ShortcutState::Released
        && parse_shortcut(&settings.sequential_paste_hotkey.lock().unwrap()).as_ref() == Some(shortcut)
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = crate::services::paste_queue::paste_next_step(app).await {
                crate::error!("Sequential paste: {error}");
            }
        });
    }
}

pub fn handle_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() != "main" {
        return;
    }
    use tauri::Emitter;
    match event {
        tauri::WindowEvent::Focused(false) => {
            panel::remember_frontmost_external_app();
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let _ = window.emit_to("main", "window-close-requested", ());
        }
        _ => {}
    }
}

#[cfg(target_os = "macos")]
const CLOSE_WINDOW_MENU: &str = "close_panel_window";

#[cfg(target_os = "macos")]
pub fn application_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, WINDOW_SUBMENU_ID};

    let menu = Menu::default(app)?;
    let close_text = PredefinedMenuItem::close_window(app, None)?.text()?;
    for item in menu.items()? {
        let Some(submenu) = item.as_submenu() else { continue };
        if submenu.id().as_ref() != WINDOW_SUBMENU_ID && submenu.text()? != "File" {
            continue;
        }
        for (index, item) in submenu.items()?.iter().enumerate() {
            let Some(predefined) = item.as_predefined_menuitem() else { continue };
            if predefined.text()? == close_text {
                submenu.remove_at(index)?;
                // Keep the native action, but let WKWebView receive the key for IME and hotkey recording.
                let close = MenuItem::with_id(app, CLOSE_WINDOW_MENU, &close_text, true, None::<&str>)?;
                submenu.insert(&close, index)?;
                break;
            }
        }
    }
    Ok(menu)
}

#[cfg(target_os = "macos")]
pub fn handle_application_menu(app: &AppHandle, event: tauri::menu::MenuEvent) {
    use tauri::Emitter;
    use tauri_nspanel::ManagerExt;

    if event.id.as_ref() == CLOSE_WINDOW_MENU
        && app.get_webview_panel("main").is_ok_and(|panel| panel.as_panel().isKeyWindow())
    {
        let _ = app.emit_to("main", "window-close-requested", ());
    }
}






