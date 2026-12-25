#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

pub mod app;
pub mod app_state;
pub mod database;
pub mod domain;
pub mod error;
pub mod global_state;
pub mod infrastructure;
pub mod logger;
pub mod services;

use crate::app::setup;
use crate::error::AppResult;
use crate::global_state::*;

fn main() -> AppResult<()> {
    #[cfg(debug_assertions)]
    let process_started_ms = chrono::Utc::now().timestamp_millis();
    // reqwest is built without a crypto provider and panics if none is installed.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--prepare-history-timing")) {
        let fixture = app::history_diagnostics::prepare_timing_fixture(
            &context.config().identifier, app::history_fixture::HISTORY_ROWS)?;
        println!("{fixture}");
        return Ok(());
    }

    let builder = tauri::Builder::default()
        .manage(app::backup::RestoreState::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    setup::handle_global_shortcut(app, shortcut, event.state());
                })
                .build(),
        );

    #[cfg(target_os = "macos")]
    let builder = builder
        .plugin(tauri_nspanel::init())
        .menu(setup::application_menu)
        .on_menu_event(setup::handle_application_menu);

    // Launching the app again brings the running instance forward: the way
    // back when the tray icon is hidden and the hotkey is forgotten.
    let register_single_instance = |builder: tauri::Builder<tauri::Wry>| {
        builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A repeated login launch leaves the running window alone.
            if args.iter().any(|arg| arg == "--minimized" || arg == "--autostart") {
                return;
            }
            let app = app.clone();
            std::thread::spawn(move || {
                let _ = app::window_manager::focus_clipboard_window(app);
            });
        }))
    };
    #[cfg(debug_assertions)]
    let builder = match app::history_diagnostics::Diagnostics::from_env(&context.config().identifier, process_started_ms)? {
        Some(diagnostics) => builder.manage(diagnostics),
        None => register_single_instance(builder),
    };
    #[cfg(not(debug_assertions))]
    let builder = register_single_instance(builder);

    let app = builder
        .setup(|app| {
            if let Err(error) = setup::init(app) {
                use tauri::Manager;
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                for window in app.webview_windows().values() {
                    let _ = window.hide();
                }
                if error.is::<app::storage_recovery::StorageError>() {
                    app::storage_recovery::choose(app.handle().clone());
                    return Ok(());
                }
                let chinese = setup::system_language_is_chinese();
                let title = if chinese { "DewClip 启动失败" } else { "DewClip couldn’t start" };
                let message = app::data_directory::localized_directory_error(&error.to_string(), chinese);
                app.dialog()
                    .message(message)
                    .title(title)
                    .kind(MessageDialogKind::Error)
                    .show(|_| std::process::exit(1));
            }
            Ok(())
        })
        .invoke_handler({
            let handler: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
            app::window_manager::toggle_window_cmd,
            app::window_manager::hide_window_cmd,
            app::window_manager::escape_window_cmd,
            app::window_manager::activate_window_focus,
            app::window_manager::activate_app_focus,
            app::window_manager::focus_clipboard_window,
            app::window_manager::set_glass_level,
            app::window_manager::supports_liquid_glass,
            app::appearance::get_appearance_state,
            app::window_manager::set_side_panel,
            app::window_manager::begin_fixed_position_setup,
            app::window_manager::save_fixed_window_position,
            app::window_manager::cancel_fixed_position_setup,
            app::window_manager::has_fixed_window_position,
            app::capsule::preview_capsule,
            app::capsule::capsule_ready,
            app::capsule::capsule_rendered,
            app::hooks::set_recording_mode,
            services::content_handler::open_content,
            services::content_handler::share_content,
            services::clipboard_ops::copy_to_clipboard,
            services::clipboard_ops::paste_format::get_paste_target,
            services::clipboard_ops::paste_format::get_paste_format_rules,
            services::clipboard_ops::paste_format::set_paste_format_rule,
            services::clipboard_ops::paste_text,
            services::clipboard_ops::paste_entry_as_markdown,
            services::clipboard_ops::paste_image_text,
            services::clipboard_ops::batch::paste_batch,
            services::clipboard_ops::batch::copy_batch,
            services::translate::translation_supported,
            services::translate::translation_status,
            services::translate::translate_text,
            services::translate::get_translation_config,
            services::translate::save_translation_config,
            services::translate::test_translation_config,
            app::commands::get_clipboard_history,
            app::commands::list_history_sources,
            app::commands::get_clipboard_list_entry,
            app::commands::search_clipboard_history,
            app::commands::delete_clipboard_entry,
            app::commands::delete_clipboard_entries,
            app::commands::get_clipboard_entry_states,
            app::commands::clear_clipboard_history,
            app::commands::undo_history_deletion,
            app::commands::get_pending_history_deletion,
            app::commands::get_clipboard_content,
            app::commands::set_sequential_hotkey,
            services::paste_queue::get_sequential_queue,
            services::paste_queue::start_sequential_session,
            services::paste_queue::start_sequential_from_entries,
            services::paste_queue::start_sequential_from_lines,
            services::paste_queue::stop_sequential_collection,
            services::paste_queue::stop_sequential_session,
            services::paste_queue::enqueue_sequential_entry,
            services::paste_queue::remove_sequential_entry,
            services::paste_queue::reorder_sequential_queue,
            services::paste_queue::clear_sequential_queue,
            services::recording_pause::get_recording_pause_state,
            services::recording_pause::pause_recording,
            services::recording_pause::resume_recording,
            services::updater::get_update_state,
            services::updater::check_for_updates_now,
            services::updater::skip_update_version,
            services::updater::dismiss_update_banner,
            services::updater::take_incomplete_update,
            services::updater::download_update_now,
            services::updater::inspect_update,
            services::updater::install_update,
            app::commands::save_setting,
            app::commands::acquire_blur_guard,
            app::commands::release_blur_guard,
            app::commands::set_window_pinned,
            app::commands::get_settings,
            app::commands::set_persistence,
            app::commands::set_silent_start,
            app::commands::set_delete_after_paste,
            app::commands::set_cleanup_rules,
            app::commands::set_app_cleanup_policies,
            app::commands::reset_settings,
            app::commands::set_tray_visible,
            app::commands::set_dock_visible,
            app::commands::get_data_path,
            services::storage_manager::get_storage_usage,
            services::storage_manager::clear_thumbnail_cache,
            services::storage_manager::run_storage_cleanup_now,
            app::commands::scan_installed_apps,
            app::commands::get_system_default_app,
            app::commands::get_associated_apps,
            app::commands::canonicalize_app_paths,
            app::commands::get_executable_icon,
            app::commands::get_file_icon,
            app::backup::export_backup,
            app::backup::inspect_backup,
            app::backup::cancel_backup_restore,
            app::backup::restore_backup,
            app::commands::open_folder,
            app::commands::set_data_path,
            app::commands::toggle_autostart,
            app::commands::is_autostart_enabled,
            app::commands::relaunch,
            app::commands::check_macos_permissions,
            app::commands::check_clipboard_access,
            app::commands::request_macos_permissions,
            app::window_manager::set_panel_lowered,
            app::commands::set_window_pin_mode,
            app::commands::get_macos_accessibility_binary_path,
            app::commands::open_macos_accessibility_settings,
            app::commands::open_macos_pasteboard_settings,
            app::commands::register_hotkey,
            app::commands::test_hotkey_available,
            app::commands::toggle_clipboard_pin,
            app::commands::add_manual_item,
            app::commands::update_item_content,
            app::commands::get_image_thumbnail,
            app::commands::get_video_thumbnail,
            app::commands::list_favorites,
            app::commands::rename_favorite_tag,
            app::commands::get_image_preview_text,
            app::commands::save_history_image,
            app::commands::reveal_local_files,
            app::commands::prepare_favorite_from_entry,
            app::commands::add_favorite_from_entry,
            app::commands::add_favorite_text,
            app::commands::update_favorite_text,
            app::commands::update_favorite_meta,
            app::commands::delete_favorite,
            app::commands::reorder_favorites,
            app::commands::paste_favorite,
            services::paste_queue::paste_next_step,
            #[cfg(debug_assertions)]
            app::history_diagnostics::debug_history_status,
            #[cfg(debug_assertions)]
            app::history_diagnostics::debug_history_sample,
            #[cfg(debug_assertions)]
            app::history_diagnostics::debug_history_seed,
            #[cfg(debug_assertions)]
            app::history_diagnostics::debug_history_copy,
            #[cfg(debug_assertions)]
            app::history_diagnostics::debug_history_cycle,
            ];
            #[cfg(debug_assertions)]
            let handler = app::history_diagnostics::guard(handler);
            handler
        })
        .on_window_event(|window, event| {
            setup::handle_window_event(window, event);
        })
        .build(context);

    match app {
        Ok(app) => {
            info!(">>> [STARTUP] Tauri app built successfully.");
            app.run(|app_handle, event| {
                if matches!(event, tauri::RunEvent::Exit) {
                    use tauri::Manager;
                    services::recording_pause::begin_exit(app_handle);
                    // 先提交暂存的复制，再清理本次会话的图片。
                    #[cfg(target_os = "macos")]
                    services::clipboard::stop_clipboard_monitor(app_handle);
                    services::clipboard::end_session_files(app_handle);
                    app::commands::thumbnail_cmd::sweep_session_previews(app_handle, true);
                    if let Some(positions) = app_handle.try_state::<app::window_positions::WindowPositions>() {
                        if let Err(error) = positions.flush() { error!("Flushing window settings: {error}"); }
                    }
                    crate::logger::flush();
                }
                if let tauri::RunEvent::ExitRequested { api, .. } = &event {
                    if !crate::app::system::ALLOW_APP_EXIT.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        // Keep the tray + clipboard daemon alive; only Quit exits.
                        api.prevent_exit();
                    }
                }
                #[cfg(target_os = "macos")]
                if let tauri::RunEvent::Reopen { .. } = event {
                    let _ = crate::app::window_manager::focus_clipboard_window(app_handle.clone());
                }
            });
            Ok(())
        }
        Err(e) => {
            error!(">>> [STARTUP] Failed to build tauri app: {}", e);
            Err(e.into())
        }
    }
}
