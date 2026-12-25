// Clipboard operations module
use crate::app_state::SessionHistory;
use crate::database::DbState;
use crate::domain::models::EntryIdentity;
use crate::error::{AppError, AppResult};
use crate::infrastructure::macos_api::window::panel_generation;
use crate::infrastructure::macos_api::permissions::{self, EventDestination, PasteRoute, PermissionPage, PermissionScope};
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, PasteHistoryChange};
use crate::infrastructure::repository::settings_repo::SettingsRepository;
use crate::services::clipboard::{
    app_likely_word_processor,
    build_exact_paste_html,
    html_has_renderable_rich_body, normalize_plain_text_for_clipboard_paste,
    plain_text_from_tabular_html, repair_html_fragment, rich_paste_needs_exact_text,
    rtf_bytes_from_named_formats, sanitize_tabular_html_for_paste,
    split_rich_html_and_image_fallback, split_rich_html_and_named_formats,
};
use base64::{engine::general_purpose, Engine as _};
use chrono::Utc;
use regex::Regex;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, State};

pub mod batch;
pub mod paste_format;
use paste_format::{PasteFormat, PasteRequest};

/// The whole pasteboard, every item and type (lossless), so an image, rich
/// text or files come back exactly after a batch paste.
pub(super) fn capture_clipboard_snapshot() -> Option<crate::infrastructure::macos_api::clipboard::PasteboardSnapshot> {
    crate::infrastructure::macos_api::clipboard::snapshot_pasteboard(64 * 1024 * 1024)
}



/// The entry's content naming its file where the history list finds it, so
/// an image the list shows also pastes after the data folder moved. Callers
/// swap it in before anything remembers the paste: the echo hash and the
/// recent paste must name the file URL written to the macOS pasteboard.
pub(crate) fn with_current_entry_file(
    app_handle: &tauri::AppHandle,
    content_type: &str,
    content: String,
) -> String {
    crate::services::content_handler::app_data_dir(app_handle)
        .and_then(|data_dir| current_entry_file(content_type, &content, &data_dir))
        .unwrap_or(content)
}

/// Where a single-file entry's file is now, if not at its stored path.
fn current_entry_file(
    content_type: &str,
    content: &str,
    data_dir: &std::path::Path,
) -> Option<String> {
    let raw_path = content.trim();
    if !matches!(content_type, "image" | "video" | "file")
        || raw_path.starts_with("data:")
        || (content_type == "file" && raw_path.contains('\n'))
    {
        return None;
    }
    let path = crate::database::resolve_entry_file_path(raw_path, data_dir)?;
    (path.as_os_str() != raw_path).then(|| path.to_string_lossy().into_owned())
}

fn resolve_rich_image_fallback_bytes(payload: &str) -> Option<Vec<u8>> {
    let value = payload.trim();

    if value.starts_with("data:image/") {
        let b64_data = value.split(',').nth(1)?;
        if b64_data.is_empty() {
            return None;
        }
        return general_purpose::STANDARD.decode(b64_data).ok();
    }

    let path = crate::services::clipboard::fallback_payload_to_path(value, std::path::Path::is_file)?;
    std::fs::read(path).ok()
}

fn rich_image_mime_from_bytes(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes).ok() {
        Some(image::ImageFormat::Jpeg) => "image/jpeg",
        Some(image::ImageFormat::Gif) => "image/gif",
        Some(image::ImageFormat::WebP) => "image/webp",
        Some(image::ImageFormat::Bmp) => "image/bmp",
        Some(image::ImageFormat::Png) => "image/png",
        _ => "image/png",
    }
}

fn rich_image_payload_to_data_url(payload: &str) -> Option<String> {
    let value = payload.trim();
    if value.starts_with("data:image/") {
        return Some(value.to_string());
    }

    let bytes = resolve_rich_image_fallback_bytes(value)?;
    let mime = rich_image_mime_from_bytes(&bytes);
    let b64 = general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{}", mime, b64))
}

fn html_has_embedded_data_image(html: &str) -> bool {
    static IMG_DATA_RE: OnceLock<Regex> = OnceLock::new();

    IMG_DATA_RE
        .get_or_init(|| {
            Regex::new(r#"(?is)<img\b[^>]*\bsrc\s*=\s*['"]data:image/[^'"]+['"]"#).unwrap()
        })
        .is_match(html)
}

fn append_fallback_image_to_html(html: &str, data_url: &str) -> String {
    let img_tag = format!(r#"<img src="{}" />"#, data_url);
    let trimmed = html.trim();

    if trimmed.is_empty() {
        return format!("<html><body>{}</body></html>", img_tag);
    }

    let lower = html.to_ascii_lowercase();
    if let Some(idx) = lower.rfind("</body>") {
        let mut out = String::with_capacity(html.len() + img_tag.len() + 1);
        out.push_str(&html[..idx]);
        if !html[..idx].ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&img_tag);
        out.push_str(&html[idx..]);
        return out;
    }

    let mut out = String::with_capacity(html.len() + img_tag.len() + 1);
    out.push_str(html.trim_end());
    out.push('\n');
    out.push_str(&img_tag);
    out
}

/// The HTML to paste plus the picture the entry was copied with, if any.
/// Office and WPS put a bitmap of the selection next to the HTML, and each
/// target picks the format it can use (WeChat the picture, Word the table).
/// Pasting both does the same as pasting from the source app, instead of
/// guessing per target which one to give.
fn materialize_rich_html_for_paste(
    html: &str,
    fallback_image_payload: Option<&str>,
) -> (String, Option<Vec<u8>>) {
    let html_with_embedded_images = crate::services::clipboard::embed_local_images(html);
    let fallback_bytes = fallback_image_payload.and_then(resolve_rich_image_fallback_bytes);

    if html_has_embedded_data_image(&html_with_embedded_images)
        || html_has_renderable_rich_body(&html_with_embedded_images)
    {
        return (html_with_embedded_images, fallback_bytes);
    }

    // Nothing to show in the HTML itself: put the picture in it too.
    let Some(data_url) = fallback_image_payload.and_then(rich_image_payload_to_data_url) else {
        return (html_with_embedded_images, fallback_bytes);
    };
    (
        append_fallback_image_to_html(&html_with_embedded_images, &data_url),
        fallback_bytes,
    )
}


enum ClipboardSource {
    History { id: i64, created_at: Option<i64> },
    Direct { content: String, content_type: String },
}

async fn copy_to_clipboard_inner(
    app_handle: tauri::AppHandle,
    state: &DbState,
    session: &SessionHistory,
    source: ClipboardSource,
    request: PasteRequest,
    delete_after_use: bool,
    move_to_top: Option<bool>,
    confirmed_missing: Option<Vec<String>>,
) -> AppResult<()> {
    let generation = panel_generation();
    let destination = resolve_paste_application();
    let (content, content_type, html_content, source) = match source {
        ClipboardSource::History { id, created_at } => {
            let (content, kind, html, entry) = entry_full(&app_handle, state, session, id, created_at)?;
            (content, kind, html, Some(entry))
        }
        ClipboardSource::Direct { content, content_type } => {
            let content = with_current_entry_file(&app_handle, &content_type, content);
            (content, content_type, None, None)
        }
    };

    let _paste_guard = PASTE_LOCK.lock().await;

    let paste = !matches!(request, PasteRequest::Copy);
    let files = if paste {
        MissingFiles::Confirm(confirmed_missing.as_deref())
    } else {
        MissingFiles::Skip
    };
    prepare_clipboard_payload(
        state,
        &destination,
        request,
        &content,
        &content_type,
        html_content.as_deref(),
        files,
        || Ok(()),
    )?;

    if paste {
        let delete = should_delete_after_paste(delete_after_use, confirmed_missing.is_some());
        perform_paste_action(
            &app_handle, state, &destination, source, delete, move_to_top, generation,
        ).await?;
    }

    Ok(())
}

/// Held from writing the clipboard until the paste keystroke has gone out.
/// Without it two quick pastes (sequential-paste presses, fast clicks on
/// history items) interleave: the second write lands before the first Cmd/Ctrl+V,
/// so one item is pasted twice and the other never.
pub static PASTE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());



#[tauri::command]
pub async fn copy_to_clipboard(
    app_handle: tauri::AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    content: String,
    content_type: String,
    paste: bool,
    id: i64,
    created_at: Option<i64>,
    delete_after_use: bool,
    paste_with_format: Option<bool>,
    move_to_top: Option<bool>,
    confirmed_missing: Option<Vec<String>>,
) -> AppResult<()> {
    let source = if id == 0 {
        ClipboardSource::Direct { content, content_type }
    } else {
        ClipboardSource::History { id, created_at }
    };
    let request = if paste {
        let format = paste_with_format.map(|keep| if keep { PasteFormat::Original } else { PasteFormat::Plain });
        PasteRequest::History(format)
    } else {
        PasteRequest::Copy
    };
    copy_to_clipboard_inner(
        app_handle,
        &state,
        &session,
        source,
        request,
        delete_after_use,
        move_to_top,
        confirmed_missing,
    )
    .await
}



/// An entry's full content, type and HTML; files resolved to where they are now.
fn entry_full(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    session: &SessionHistory,
    id: i64,
    created_at: Option<i64>,
) -> AppResult<(String, String, Option<String>, EntryIdentity)> {
    let (content, kind, html, source) = read_entry(&state.repo, session, id, created_at)?;
    Ok((with_current_entry_file(app_handle, &kind, content), kind, html, source))
}

fn read_entry(
    repo: &impl ClipboardRepository,
    session: &SessionHistory,
    id: i64,
    created_at: Option<i64>,
) -> AppResult<(String, String, Option<String>, EntryIdentity)> {
    let entry = if id > 0 {
        repo.get_entry_content_with_html(id)?
    } else {
        let items = session.0.read().unwrap();
        items
            .iter()
            .find(|item| item.id == id)
            .map(|item| (item.content.clone(), item.content_type.clone(), item.html_content.clone(), item.created_at))
    };
    let (content, kind, html, observed_created_at) = entry
        .filter(|entry| created_at.is_none_or(|expected| expected == entry.3))
        .ok_or_else(|| AppError::Validation("content_unavailable".into()))?;
    Ok((content, kind, html, EntryIdentity { id, created_at: observed_created_at }))
}

async fn paste_plain_string(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    destination: &PasteDestination,
    text: &str,
    source: Option<EntryIdentity>,
    delete_after_use: bool,
    move_to_top: Option<bool>,
    generation: u64,
) -> AppResult<()> {
    write_plain_text(text, || Ok(()))?;
    perform_paste_action(app_handle, state, destination, source, delete_after_use, move_to_top, generation).await
}

fn favorite_paste_options(
    copy_only: bool, plain: bool, confirmed_missing: Option<&[String]>,
) -> (PasteRequest, MissingFiles<'_>) {
    let request = if copy_only { PasteRequest::Copy } else { PasteRequest::Favorite { plain } };
    (request, MissingFiles::Confirm(confirmed_missing))
}

/// Pastes content that isn't a history entry (常用). Nothing to delete or move.
pub(crate) async fn paste_stored_content(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    destination: &PasteDestination,
    content: &str,
    content_type: &str,
    html: Option<&str>,
    copy_only: bool,
    plain: bool,
    confirmed_missing: Option<&[String]>,
    generation: u64,
) -> AppResult<()> {
    let _paste_guard = PASTE_LOCK.lock().await;
    let (request, files) = favorite_paste_options(copy_only, plain, confirmed_missing);
    prepare_clipboard_payload(state, destination, request, content, content_type, html, files, || Ok(()))?;
    if matches!(request, PasteRequest::Copy) {
        return Ok(());
    }
    perform_paste_action(app_handle, state, destination, None, false, Some(false), generation).await
}

/// Pastes text prepared by the editor or translation panel.
#[tauri::command]
pub async fn paste_text(
    app_handle: tauri::AppHandle,
    state: State<'_, DbState>,
    text: String,
    source: Option<EntryIdentity>,
    delete_after_use: Option<bool>,
    move_to_top: Option<bool>,
) -> AppResult<()> {
    if text.is_empty() {
        return Ok(());
    }
    let generation = panel_generation();
    let destination = resolve_paste_application();
    let _paste_guard = PASTE_LOCK.lock().await;
    paste_plain_string(
        &app_handle,
        &state,
        &destination,
        &text,
        source,
        delete_after_use.unwrap_or(false),
        move_to_top,
        generation,
    )
    .await
}

/// 选择粘贴格式 › Markdown 文本.
#[tauri::command]
pub async fn paste_entry_as_markdown(
    app_handle: tauri::AppHandle,
    state: State<'_, DbState>,
    session: State<'_, SessionHistory>,
    id: i64,
    created_at: Option<i64>,
    delete_after_use: Option<bool>,
    move_to_top: Option<bool>,
) -> AppResult<()> {
    copy_to_clipboard_inner(
        app_handle,
        &state,
        &session,
        ClipboardSource::History { id, created_at },
        PasteRequest::History(Some(PasteFormat::Markdown)),
        delete_after_use.unwrap_or(false),
        move_to_top,
        None,
    )
    .await
}

/// 粘贴为文字: the text recognized in an image. Copy-time OCR usually has it
/// ready; if not, recognize now.
#[tauri::command]
pub async fn paste_image_text(
    app_handle: tauri::AppHandle,
    state: State<'_, DbState>,
    id: i64,
    created_at: Option<i64>,
    delete_after_use: Option<bool>,
    move_to_top: Option<bool>,
) -> AppResult<()> {
    let generation = panel_generation();
    let destination = resolve_paste_application();
    let (text, source) = crate::services::ocr::text_for_entry(&app_handle, id, created_at).await?;
    if text.trim().is_empty() {
        return Err(AppError::Validation("ocr_no_text".to_string()));
    }
    let _paste_guard = PASTE_LOCK.lock().await;
    paste_plain_string(
        &app_handle,
        &state,
        &destination,
        &text,
        Some(source),
        delete_after_use.unwrap_or(false),
        move_to_top,
        generation,
    )
    .await
}

/// Pause between steps of a batch paste. Slow (Electron) apps read the
/// clipboard late, and the next step must not overwrite it before they do.
pub(super) const BATCH_STEP_DELAY_MS: u64 = 350;
/// Time for the target to read the last step before the clipboard is restored.
pub(super) const BATCH_RESTORE_DELAY_MS: u64 = 450;

/// Clears the pause even if a step fails. Other owners (hotkey recording)
/// keep their own hold.
struct MonitorPause;

impl MonitorPause {
    fn start() -> Self {
        crate::global_state::pause_clipboard_monitor(crate::global_state::PAUSE_BATCH_PASTE);
        Self
    }
}

impl Drop for MonitorPause {
    fn drop(&mut self) {
        crate::global_state::resume_clipboard_monitor(crate::global_state::PAUSE_BATCH_PASTE);
    }
}

/// The user's clipboard goes back only over the batch's own write, never over
/// something copied meanwhile.
fn should_restore_clipboard(last_write: Option<isize>, current: isize, still_ours: bool) -> bool {
    last_write == Some(current) && still_ours
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteMode {
    Regular,
    Sequential,
}

impl PasteMode {
    // Zero means the paste can proceed now.
    fn modifier_poll_delay(self, flags: u64, remaining: Duration) -> AppResult<Duration> {
        // Shift, Control and Option occupy bits 17–19. Command is bit 20.
        let mask = match self {
            Self::Regular => 0b111 << 17,
            Self::Sequential => 0b1111 << 17,
        };
        if flags & mask == 0 {
            return Ok(Duration::ZERO);
        }
        if self == Self::Sequential && remaining.is_zero() {
            return Err(AppError::Validation("sequential_release_modifiers".into()));
        }
        Ok(remaining.min(Duration::from_millis(15)))
    }

    pub(super) async fn wait_for_modifiers(self) -> AppResult<()> {
        let timeout = match self {
            Self::Regular => Duration::from_secs(1),
            Self::Sequential => Duration::from_millis(400),
        };
        let deadline = Instant::now() + timeout;
        loop {
            let flags = crate::infrastructure::macos_api::permissions::keyboard_modifier_flags();
            let delay = self.modifier_poll_delay(flags, deadline.saturating_duration_since(Instant::now()))?;
            if delay.is_zero() {
                return Ok(());
            }
            tokio::time::sleep(delay).await;
        }
    }
}

pub(super) async fn focus_for_paste(app_handle: &tauri::AppHandle, generation: u64, target: PasteTarget) -> AppResult<()> {
    let handle = app_handle.clone();
    let (finished, completion) = tokio::sync::oneshot::channel();
    let unavailable = || AppError::Validation("paste_target_unavailable".into());
    app_handle.run_on_main_thread(move || {
        if !finished.is_closed() {
            let _ = finished.send(prepare_paste_focus_on_main(&handle, generation, target));
        }
    }).map_err(|_| unavailable())?;
    tokio::time::timeout(std::time::Duration::from_millis(300), completion)
        .await.map_err(|_| unavailable())?.map_err(|_| unavailable())?
}

fn newer_panel_is_visible(requested: u64, current: u64, visible: bool) -> bool {
    requested != current && visible
}

fn prepare_paste_focus_on_main(handle: &tauri::AppHandle, generation: u64, target: PasteTarget) -> AppResult<()> {
    use crate::infrastructure::macos_api::window as panel;
    let Some(window) = handle.get_webview_window("main") else { return Ok(()) };
    let pinned = crate::WINDOW_PINNED.load(Ordering::Relaxed);
    let visible = panel::is_clipboard_panel_visible() || window.is_visible().unwrap_or(false);
    if newer_panel_is_visible(generation, panel_generation(), visible) {
        return Err(AppError::Validation("paste_target_unavailable".into()));
    }
    panel::set_window_focusable(&window, false);
    if !pinned {
        crate::app::window_manager::hide_window_on_main(handle)
            .map_err(|_| AppError::Validation("paste_target_unavailable".into()))?;
    } else if panel::is_clipboard_panel_available(handle) && !panel::resign_clipboard_panel_key_on_main(handle) {
        return Err(AppError::Validation("paste_target_unavailable".into()));
    }
    handoff_macos_focus_for_paste(target, visible || pinned);
    Ok(())
}

/// Give keyboard ownership back to the paste target without needlessly
/// re-activating its whole application. A non-activating NSPanel can be key
/// while the target remains frontmost; calling `activateWithOptions` in that
/// state reorders/flashes the target application's windows.
#[cfg(target_os = "macos")]
fn handoff_macos_focus_for_paste(target: PasteTarget, panel_active: bool) -> bool {
    let frontmost = crate::infrastructure::macos_api::window::get_active_app_snapshot().pid;
    let Some(prev_pid) = target.handoff_pid(panel_active, frontmost, std::process::id()) else {
        return false;
    };
    if prev_pid != 0 {
        if crate::infrastructure::macos_api::apps::activate_app_by_pid_soft(prev_pid as i32) {
            return true;
        }
        return crate::infrastructure::macos_api::apps::activate_app_by_pid(prev_pid as i32);
    }

    let prev_app = crate::global_state::get_last_active_app_name();
    if prev_app.trim().is_empty() {
        return false;
    }
    crate::infrastructure::macos_api::apps::activate_app_by_name(&prev_app)
}

/// The local files a media entry pastes, or None when its content is not a
/// list of absolute paths (image data, a plain text fallback).
fn payload_file_paths(content: &str, content_type: &str) -> Option<Vec<String>> {
    if !matches!(content_type, "image" | "video" | "file") || content.starts_with("data:") {
        return None;
    }
    if content_type == "image" && std::path::Path::new(content).is_absolute() {
        return Some(vec![content.to_owned()]);
    }
    let file_paths = content
        .lines()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!file_paths.is_empty()
        && file_paths
            .iter()
            .all(|path| std::path::Path::new(path).is_absolute()))
    .then_some(file_paths)
}

pub(super) enum MissingFiles<'a> {
    Confirm(Option<&'a [String]>),
    Skip,
}

pub(super) struct PayloadFiles {
    available: Vec<String>,
    missing: Vec<String>,
}

pub(super) fn inspect_payload_files(
    content: &str, content_type: &str, policy: MissingFiles<'_>,
) -> AppResult<Option<PayloadFiles>> {
    let Some(paths) = payload_file_paths(content, content_type) else {
        return Ok(None);
    };
    let (available, missing): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| {
        let path = std::path::Path::new(path);
        if content_type == "image" { path.is_file() } else { path.exists() }
    });
    if available.is_empty() {
        return Err(AppError::Validation("file_missing".to_string()));
    }
    if let MissingFiles::Confirm(confirmed) = policy {
        confirm_missing_files(&missing, confirmed)?;
    }
    Ok(Some(PayloadFiles { available, missing }))
}

fn confirm_missing_files(missing: &[String], confirmed: Option<&[String]>) -> AppResult<()> {
    // 用户确认期间文件可能再次变化，只接受本次检查中相同的缺失列表。
    if !missing.is_empty() && confirmed != Some(missing) {
        let paths = serde_json::to_string(missing).expect("file paths are strings");
        return Err(AppError::Validation(format!("files_partially_missing {paths}")));
    }
    Ok(())
}

pub(super) fn should_delete_after_paste(requested: bool, partial: bool) -> bool {
    requested && !partial
}

pub(super) fn check_payload_files(content: &str, content_type: &str) -> AppResult<Option<Vec<String>>> {
    Ok(inspect_payload_files(content, content_type, MissingFiles::Confirm(None))?.map(|files| files.available))
}

pub(super) fn prepare_clipboard_payload(
    state: &DbState,
    destination: &PasteDestination,
    request: PasteRequest,
    content: &str,
    content_type: &str,
    html_content: Option<&str>,
    policy: MissingFiles<'_>,
    before_write: impl FnOnce() -> AppResult<()>,
) -> AppResult<usize> {
    if matches!(content_type, "image" | "video" | "file") {
        let files = inspect_payload_files(content, content_type, policy)?;
        let missing = files.as_ref().map_or(0, |files| files.missing.len());
        write_media_payload(content, content_type, files.map(|files| files.available), before_write)?;
        return Ok(missing);
    }
    let target = destination.application.as_ref();
    let format = request.format(&state.repo.reader, target, content_type, content, html_content);
    match (format, html_content) {
        (PasteFormat::Original, Some(html)) => write_rich_text_payload(content, html, target, before_write)?,
        (PasteFormat::Markdown, _) => {
            let markdown = crate::services::markdown::entry_to_markdown(content, content_type, html_content);
            write_plain_text(&markdown, before_write)?;
        }
        _ => write_plain_text(content, before_write)?,
    }
    Ok(0)
}

fn write_media_payload(
    content: &str, content_type: &str, file_paths: Option<Vec<String>>,
    before_write: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    if let Some(file_paths) = file_paths {
        if content_type == "image" {
            // For image type with local path, read pixels for better compatibility with chat apps
            let image_path = &file_paths[0];
            let bytes = std::fs::read(image_path).map_err(|_| {
                AppError::Validation("file_missing".to_string())
            })?;
            copy_image_bytes_to_clipboard(bytes, Some(image_path), before_write)?;
        } else {
            #[cfg(target_os = "macos")]
            {
                before_write()?;
                crate::infrastructure::macos_api::clipboard::set_clipboard_files(
                    file_paths,
                )
                .map_err(AppError::Internal)?;
            }
        }
    } else if content_type == "image" {
        let b64_data = if content.starts_with("data:image") {
            content.split(',').nth(1).unwrap_or(content)
        } else {
            content
        };

        let bytes = general_purpose::STANDARD
            .decode(b64_data)
            .map_err(|e| AppError::Internal(format!("无法读取图片内容。\n详情：{}", e)))?;

        copy_image_bytes_to_clipboard(bytes, None, before_write)?;
    } else {
        before_write()?;
        #[cfg(target_os = "macos")]
        crate::infrastructure::macos_api::clipboard::set_clipboard_text_and_html(
            content, "",
        )
        .map_err(AppError::Internal)?;
        #[cfg(not(target_os = "macos"))]
        {
            let mut clipboard = arboard::Clipboard::new().map_err(AppError::from)?;
            clipboard
                .set_text(content.to_string())
                .map_err(AppError::from)?;
        }
    }
    Ok(())
}

fn write_rich_text_payload(
    content: &str, html: &str, target: Option<&PasteApplication>,
    before_write: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    let (html_without_formats, named_formats) =
        split_rich_html_and_named_formats(html);
    let (clean_html, fallback_image_data_url) =
        split_rich_html_and_image_fallback(&html_without_formats);
    let base_html = if clean_html.trim().is_empty() {
        repair_html_fragment(html)
    } else {
        repair_html_fragment(&clean_html)
    };
    let (final_html, image_bytes) = materialize_rich_html_for_paste(
        &base_html,
        fallback_image_data_url.as_deref(),
    );
    let (paste_plain, paste_html) = rich_paste_text(content, &final_html);

    #[cfg(target_os = "macos")]
    {
        let paste_rtf = if target.is_some_and(|app| app_likely_word_processor(&app.name, app.bundle_id.as_deref())) {
            rtf_bytes_from_named_formats(&named_formats)
        } else {
            None
        };
        before_write()?;
        crate::infrastructure::macos_api::clipboard::set_clipboard_text_html_rtf_and_image(
            &paste_plain,
            &paste_html,
            paste_rtf,
            image_bytes,
        )
        .map_err(AppError::Internal)?;
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let _ = image_bytes;
        let mut clipboard = arboard::Clipboard::new().map_err(AppError::from)?;
        clipboard
            .set_html(paste_html, Some(paste_plain))
            .map_err(AppError::from)?;
    }
    Ok(())
}

fn rich_paste_text(content: &str, final_html: &str) -> (String, String) {
    let mut paste_html = sanitize_tabular_html_for_paste(final_html);
    let mut paste_plain = plain_text_from_tabular_html(&paste_html)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| normalize_plain_text_for_clipboard_paste(content));
    if rich_paste_needs_exact_text(content, &paste_html) {
        paste_plain = normalize_plain_text_for_clipboard_paste(content);
        paste_html =
            sanitize_tabular_html_for_paste(&build_exact_paste_html(content));
    }
    (paste_plain, paste_html)
}

/// Writes the picture of a rich entry as image formats only. Unlike a plain
/// image paste there is no file next to it: a copied table is not a file, and
/// chat apps would send one as an attachment.



fn encode_png_from_rgba(rgba: &image::RgbaImage) -> AppResult<Vec<u8>> {
    let mut png_buf = Vec::new();
    image::DynamicImage::ImageRgba8(rgba.clone())
        .write_to(
            &mut std::io::Cursor::new(&mut png_buf),
            image::ImageFormat::Png,
        )
        .map_err(|e| AppError::Internal(format!("无法生成图片。\n详情：{}", e)))?;
    Ok(png_buf)
}

fn copy_image_bytes_to_clipboard(
    bytes: Vec<u8>, source_path: Option<&str>, before_write: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    #[cfg(target_os = "macos")]
    {
        let extension = crate::database::image_extension_from_magic(&bytes).unwrap_or("png");
        let static_png = if extension == "png" {
            None
        } else if extension == "heic" {
            crate::infrastructure::macos_api::clipboard::encode_clipboard_png(&bytes, 60_000_000)
        } else {
            let image = image::load_from_memory(&bytes)
                .map_err(|e| AppError::Internal(format!("无法打开图片。\n详情：{e}")))?
                .into_rgba8();
            Some(encode_png_from_rgba(&image)?)
        };
        let file_path = source_path.filter(|path| std::path::Path::new(path).is_file());
        before_write()?;
        crate::infrastructure::macos_api::clipboard::set_clipboard_image(
            &bytes,
            extension,
            static_png.as_deref(),
            file_path,
        )
        .map_err(AppError::Internal)?;
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = source_path;
        let rgba = image::load_from_memory(&bytes)?.into_rgba8();
        let (width, height) = rgba.dimensions();
        before_write()?;
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: width as usize,
            height: height as usize,
            bytes: rgba.into_raw().into(),
        })?;
    }
    Ok(())
}

fn write_plain_text(content: &str, before_write: impl FnOnce() -> AppResult<()>) -> AppResult<()> {
    // Use the platform line-ending conversion without trimming. In particular,
    // trailing spaces and tabs are part of the clipboard payload and must survive
    // a history-item click exactly as captured.
    let paste_text = normalize_plain_text_for_clipboard_paste(content);
    before_write()?;

    #[cfg(target_os = "macos")]
    {
        crate::infrastructure::macos_api::clipboard::set_clipboard_text_and_html(&paste_text, "")
            .map_err(AppError::Internal)?;
    }


    Ok(())
}

/// How long a refused hand-off may take to bring the target forward.
const PASTE_TARGET_WAIT_MS: u64 = 300;
const PASTE_TARGET_POLL_MS: u64 = 20;

pub(crate) struct PasteDestination {
    pub(super) target: PasteTarget,
    pub(super) application: Option<PasteApplication>,
}

pub(super) struct PasteApplication {
    pub pid: u32,
    pub bundle_id: Option<String>,
    pub name: String,
    pub path: Option<String>,
}

pub(super) fn authorized_route(route: PasteRoute) -> AppResult<PasteRoute> {
    match route {
        PasteRoute::CopyOnly => Err(AppError::Validation("accessibility_permission_required".into())),
        _ => Ok(route),
    }
}

impl PasteDestination {
    fn bundle_id(&self) -> Option<&str> {
        self.application.as_ref()?.bundle_id.as_deref().filter(|id| !id.trim().is_empty())
    }

    pub(super) fn name(&self) -> &str {
        self.application.as_ref().map_or("", |app| app.name.trim())
    }

    pub(super) fn require_permission(&self) -> AppResult<PasteRoute> {
        authorized_route(permissions::paste_route(self.bundle_id()))
    }

    pub(super) fn before_write(&self) -> AppResult<()> {
        if PermissionPage::current() == PermissionPage::ProtectionOverride {
            self.require_permission()?;
        }
        Ok(())
    }

    pub(super) fn notify_if_missing(app: &tauri::AppHandle) {
        if PermissionPage::current() != PermissionPage::ProtectionOverride
            || permissions::permission_status().scope == PermissionScope::None
        {
            let _ = app.emit("accessibility-permission-required", ());
        }
    }

    pub(super) fn permission_error(&self, app: &tauri::AppHandle, copied: bool) -> AppError {
        Self::notify_if_missing(app);
        if PermissionPage::current() != PermissionPage::ProtectionOverride {
            let code = if copied { "paste_copied_only" } else { "accessibility_permission_required" };
            return AppError::Validation(code.into());
        }
        let code = if copied { "paste_target_copied" } else { "paste_target_denied" };
        AppError::Validation(format!("{code} {}", self.name()).trim_end().to_owned())
    }

    fn confirmed_target_process(
        &self, frontmost: i32, bundle_id: Option<&str>, own_pid: u32,
    ) -> AppResult<EventDestination> {
        if frontmost <= 0 || frontmost as u32 != self.target.pid() || frontmost as u32 == own_pid
            || bundle_id.is_none() || bundle_id != self.bundle_id()
        {
            return Err(AppError::Validation("paste_target_unavailable".into()));
        }
        Ok(EventDestination::Process(frontmost))
    }

    fn event_destination(&self, route: PasteRoute) -> AppResult<EventDestination> {
        match route {
            PasteRoute::System => Ok(EventDestination::System),
            PasteRoute::CopyOnly => Err(AppError::Validation("accessibility_permission_required".into())),
            PasteRoute::Target => objc2::rc::autoreleasepool(|_| {
                let app = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication()
                    .ok_or_else(|| AppError::Validation("paste_target_unavailable".into()))?;
                self.confirmed_target_process(
                    app.processIdentifier(), app.bundleIdentifier().map(|id| id.to_string()).as_deref(),
                    std::process::id(),
                )
            }),
        }
    }
}

pub(crate) fn resolve_paste_application() -> PasteDestination {
    let target = PasteTarget::for_paste();
    let application = objc2::rc::autoreleasepool(|_| {
        let pid = target.external_pid(std::process::id())?;
        let app = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)?;
        Some(PasteApplication {
            pid,
            bundle_id: app.bundleIdentifier().map(|id| id.to_string()),
            name: app.localizedName().map(|name| name.to_string()).unwrap_or_default(),
            path: app.bundleURL().and_then(|url| url.path()).map(|path| path.to_string()),
        })
    });
    PasteDestination { target, application }
}

#[derive(Clone, Copy)]
pub(super) enum PasteTarget {
    PreviousApp(u32),
    ForegroundApp(u32),
}

impl PasteTarget {
    fn pid(self) -> u32 {
        let (Self::PreviousApp(pid) | Self::ForegroundApp(pid)) = self;
        pid
    }

    fn external_pid(self, own: u32) -> Option<u32> {
        let pid = self.pid();
        (pid != 0 && pid != own).then_some(pid)
    }

    fn handoff_pid(self, panel_active: bool, frontmost: u32, own: u32) -> Option<u32> {
        match self {
            Self::PreviousApp(pid) => (panel_active && (pid == 0 || frontmost != pid)).then_some(pid),
            // 批量粘贴只能从本程序交还焦点，不能抢回用户已切走的应用。
            Self::ForegroundApp(pid) => (pid != 0 && frontmost == own).then_some(pid),
        }
    }

    pub(super) fn previous_app() -> Self {
        Self::PreviousApp(crate::global_state::LAST_ACTIVE_APP_PID.load(Ordering::Relaxed))
    }

    fn for_paste() -> Self {
        use crate::infrastructure::macos_api::window;
        Self::select_for_sequential_paste(
            window::is_clipboard_panel_visible(),
            window::get_active_app_snapshot().pid,
            std::process::id(),
            crate::global_state::LAST_ACTIVE_APP_PID.load(Ordering::Relaxed),
        )
    }

    fn select_for_sequential_paste(panel_visible: bool, foreground: u32, own: u32, previous: u32) -> Self {
        if panel_visible || foreground == own {
            Self::PreviousApp(previous)
        } else {
            Self::ForegroundApp(foreground)
        }
    }
}

/// Whether Cmd+V would reach the paste target. With no target known, any
/// other app in front will do; the app itself never.
fn paste_target_ready(target_pid: u32, frontmost_pid: u32, own_pid: u32) -> bool {
    if frontmost_pid == 0 || frontmost_pid == own_pid {
        return false;
    }
    target_pid == 0 || frontmost_pid == target_pid
}

fn paste_target_is_frontmost(target_pid: u32) -> bool {
    paste_target_ready(
        target_pid,
        crate::infrastructure::macos_api::window::get_active_app_snapshot().pid,
        std::process::id(),
    )
}

/// The normal path is already frontmost and proceeds at once. Otherwise the
/// hand-off is retried; a target that never comes forward stops the paste,
/// so the keystroke can't land in another app.
pub(super) async fn ensure_paste_target_frontmost(target: PasteTarget) -> AppResult<()> {
    let target_pid = target.pid();
    let unknown_foreground = matches!(target, PasteTarget::ForegroundApp(0));
    if !unknown_foreground && paste_target_is_frontmost(target_pid) {
        return Ok(());
    }
    if let PasteTarget::PreviousApp(pid) = target {
        handoff_macos_focus_for_paste(target, true);
        let mut waited = 0;
        while waited < PASTE_TARGET_WAIT_MS {
            tokio::time::sleep(std::time::Duration::from_millis(PASTE_TARGET_POLL_MS)).await;
            waited += PASTE_TARGET_POLL_MS;
            if paste_target_is_frontmost(pid) {
                return Ok(());
            }
        }
    }
    Err(AppError::Validation("paste_target_unavailable".to_string()))
}

/// The keystroke goes only to a confirmed target, and `after` (delete after
/// paste, use count, move to top) runs only once the keystroke went out.
pub(super) async fn paste_and_then<T>(
    confirm_target: impl std::future::Future<Output = AppResult<()>>,
    send_keystroke: impl FnOnce() -> AppResult<()>,
    after: impl std::future::Future<Output = AppResult<T>>,
) -> AppResult<T> {
    confirm_target.await?;
    send_keystroke()?;
    after.await
}

pub(super) async fn paste_to_target_and_then<T>(
    destination: &PasteDestination,
    clipboard_change: isize,
    mode: PasteMode,
    after: impl std::future::Future<Output = AppResult<T>>,
) -> AppResult<T> {
    paste_and_then(
        ensure_paste_target_frontmost(destination.target),
        || send_paste_keystroke(destination, clipboard_change, mode),
        after,
    ).await
}

async fn perform_paste_action(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    destination: &PasteDestination,
    source: Option<EntryIdentity>,
    delete_after_use: bool,
    move_to_top: Option<bool>,
    generation: u64,
) -> AppResult<()> {
    if destination.require_permission().is_err() {
        return Err(destination.permission_error(app_handle, true));
    }
    let target = destination.target;
    let change = crate::infrastructure::macos_api::clipboard::change_count();
    focus_for_paste(app_handle, generation, target).await?;
    PasteMode::Regular.wait_for_modifiers().await?;
    let result = paste_to_target_and_then(destination, change, PasteMode::Regular,
        handle_post_paste_actions(app_handle, state, source, delete_after_use, move_to_top),
    ).await;
    match result {
        Err(AppError::Validation(reason)) if reason == "accessibility_permission_required" => {
            Err(destination.permission_error(app_handle, true))
        }
        other => other,
    }
}

fn checked_paste_event(
    destination: &PasteDestination,
    permission: impl FnOnce() -> AppResult<PasteRoute>,
    check_modifiers: impl FnOnce() -> AppResult<()>,
    frontmost: impl FnOnce() -> bool,
    clipboard_current: impl FnOnce() -> bool,
) -> AppResult<EventDestination> {
    let route = permission()?;
    check_modifiers()?;
    // 定向发送在同一次前台查询里核对进程和应用标识。
    if route == PasteRoute::System && !frontmost() {
        return Err(AppError::Validation("paste_target_unavailable".into()));
    }
    let event = destination.event_destination(route)?;
    if !clipboard_current() {
        return Err(AppError::Validation("clipboard_changed_during_paste".into()));
    }
    Ok(event)
}

/// Errors when the keystroke could not be sent: callers then skip the
/// after-paste steps (a deletion would lose an entry that was never pasted).
fn send_paste_keystroke(destination: &PasteDestination, clipboard_change: isize, mode: PasteMode) -> AppResult<()> {
    use crate::infrastructure::macos_api::clipboard;
    let key_code = permissions::command_v_key_code()
        .ok_or_else(|| AppError::Validation("paste_target_unavailable".into()))?;
    let event_destination = checked_paste_event(
        destination,
        || destination.require_permission(),
        || mode.modifier_poll_delay(permissions::keyboard_modifier_flags(), Duration::ZERO)
            .map(|_| ()),
        || paste_target_is_frontmost(destination.target.pid()),
        || clipboard::is_own_change(clipboard_change) && clipboard::change_count() == clipboard_change,
    )?;
    if !permissions::send_command_v(key_code, event_destination) {
        crate::error!("Native Command+V dispatch failed");
        return Err(AppError::Internal("paste_keystroke_failed".to_string()));
    }
    Ok(())
}

pub(super) async fn handle_post_paste_actions(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    source: Option<EntryIdentity>,
    delete_after_use: bool,
    move_to_top: Option<bool>,
) -> AppResult<()> {
    let Some(source) = source else { return Ok(()); };
    let change = record_paste_history(app_handle, state, source, delete_after_use, move_to_top)?;
    if matches!(change, Some(PasteHistoryChange::Deleted)) {
        crate::services::paste_queue::remove_deleted_items(app_handle, |identity| identity == source).await;
    }
    Ok(())
}

pub(super) fn record_paste_history(
    app_handle: &tauri::AppHandle,
    state: &DbState,
    source: EntryIdentity,
    delete_after_use: bool,
    move_to_top: Option<bool>,
) -> AppResult<Option<PasteHistoryChange>> {
    let should_move_to_top = match move_to_top {
        Some(value) => value,
        None => state.settings_repo.get("app.move_to_top_after_paste")?.as_deref() == Some("true"),
    };

    let change = if source.id > 0 {
        let data_dir = delete_after_use.then(|| {
            app_handle.state::<crate::app_state::AppDataDir>().0.lock().unwrap().clone()
        });
        state.repo.apply_paste_history(source, delete_after_use, should_move_to_top, data_dir.as_deref())?
    } else {
        let session = app_handle.state::<SessionHistory>();
        let mut items = session.0.write().unwrap();
        if let Some(position) = items.iter().position(|entry| source.matches(entry)) {
            let entry = &mut items[position];
            if delete_after_use && !entry.is_pinned && entry.tags.is_empty() {
                items.remove(position);
                Some(PasteHistoryChange::Deleted)
            } else {
                let now = Utc::now().timestamp_millis();
                entry.use_count += 1;
                entry.last_used_at = now;
                if should_move_to_top {
                    entry.timestamp = now;
                    entry.sort_at = now;
                }
                Some(if should_move_to_top { PasteHistoryChange::MovedToTop } else { PasteHistoryChange::Used })
            }
        } else {
            None
        }
    };
    match change {
        Some(PasteHistoryChange::Deleted) => {
            if source.id < 0 {
                crate::app::commands::thumbnail_cmd::sweep_session_previews(app_handle, false);
            }
            let _ = app_handle.emit("clipboard-removed", source);
        }
        Some(PasteHistoryChange::Used | PasteHistoryChange::MovedToTop) => {
            use crate::app::commands::history_cmd::{current_history_entry, emit_history_entry};
            match current_history_entry(app_handle, source) {
                Ok(Some(entry)) => emit_history_entry(app_handle, entry),
                Ok(None) => {}
                Err(error) => crate::error!("Reading updated paste history: {error}"),
            }
        }
        None => {}
    }
    Ok(change)
}



#[cfg(test)]
mod paste_flow_tests {
    use super::{
        check_payload_files, paste_and_then, paste_target_ready, should_restore_clipboard, PasteTarget,
    };
    use crate::error::{AppError, AppResult};
    use std::cell::Cell;
    use std::time::Duration;
    use super::{
        authorized_route, newer_panel_is_visible, EventDestination, PasteApplication, PasteDestination,
        PasteMode, PasteRoute,
    };

    #[test]
    fn a_target_grant_requires_the_same_frontmost_process_and_bundle_at_dispatch() {
        let bundle = "com.apple.Notes";
        let destination = PasteDestination {
            target: PasteTarget::PreviousApp(83),
            application: Some(PasteApplication {
                pid: 83, bundle_id: Some(bundle.into()), name: "Notes".into(), path: None,
            }),
        };
        let confirm = |pid, id| destination.confirmed_target_process(pid, id, 77);
        assert_eq!(confirm(83, Some(bundle)).unwrap(), EventDestination::Process(83));
        assert!(confirm(91, Some(bundle)).is_err());
        assert!(confirm(83, Some("com.apple.mail")).is_err());
        assert!(confirm(83, None).is_err());
        assert!(confirm(0, None).is_err());
        assert!(destination.event_destination(PasteRoute::CopyOnly).is_err());
    }

    #[test]
    fn system_dispatch_does_not_require_a_bundle_identifier() {
        let destination = PasteDestination {
            target: PasteTarget::ForegroundApp(83),
            application: Some(PasteApplication {
                pid: 83, bundle_id: None, name: "Emacs".into(), path: None,
            }),
        };
        assert!(paste_target_ready(destination.target.pid(), 83, 77));
        assert!(!paste_target_ready(destination.target.pid(), 91, 77));
        assert_eq!(destination.event_destination(PasteRoute::System).unwrap(), EventDestination::System);
        assert!(destination.confirmed_target_process(83, None, 77).is_err());
    }

    #[test]
    fn switching_during_authorization_or_copying_during_modifier_checks_stops_dispatch() {
        let destination = PasteDestination {
            target: PasteTarget::ForegroundApp(83),
            application: None,
        };
        for switched in [true, false] {
            let frontmost = Cell::new(83);
            let count = Cell::new(10);
            let modifiers_checked = Cell::new(false);
            let event = super::checked_paste_event(
                &destination,
                || {
                    if switched { frontmost.set(91); }
                    authorized_route(PasteRoute::System)
                },
                || {
                    modifiers_checked.set(true);
                    if !switched { count.set(11); }
                    Ok(())
                },
                || {
                    assert!(modifiers_checked.get());
                    paste_target_ready(destination.target.pid(), frontmost.get(), 77)
                },
                || count.get() == 10,
            );
            let reason = if switched { "paste_target_unavailable" } else { "clipboard_changed_during_paste" };
            assert!(matches!(event, Err(AppError::Validation(code)) if code == reason));
        }
    }

    #[test]
    fn revocation_before_dispatch_skips_all_after_paste_history_changes() {
        for initial in [PasteRoute::System, PasteRoute::Target] {
            let after = Cell::new(false);
            let result = tauri::async_runtime::block_on(paste_and_then(
                async { authorized_route(initial).map(|_| ()) },
                || authorized_route(PasteRoute::CopyOnly).map(|_| ()),
                async { after.set(true); Ok(()) },
            ));
            assert!(matches!(result, Err(AppError::Validation(code)) if code == "accessibility_permission_required"));
            assert!(!after.get());
        }
    }

    #[test]
    fn held_command_allows_regular_paste_immediately() {
        let command = 1 << 20;
        let remaining = Duration::from_secs(1);
        assert_eq!(PasteMode::Regular.modifier_poll_delay(command, remaining).unwrap(), Duration::ZERO);
        assert!(PasteMode::Sequential.modifier_poll_delay(command, remaining).unwrap() > Duration::ZERO);
        assert!(PasteMode::Sequential.modifier_poll_delay(command, Duration::ZERO).is_err());
    }

    #[test]
    fn regular_paste_proceeds_when_shift_control_or_option_outlasts_the_wait() {
        for flags in [1 << 17, 1 << 18, 1 << 19] {
            assert!(PasteMode::Regular.modifier_poll_delay(flags, Duration::from_secs(1)).unwrap() > Duration::ZERO);
            assert_eq!(PasteMode::Regular.modifier_poll_delay(flags, Duration::ZERO).unwrap(), Duration::ZERO);
            assert!(PasteMode::Sequential.modifier_poll_delay(flags, Duration::ZERO).is_err());
        }
    }

    #[test]
    fn queued_paste_leaves_a_reopened_panel_visible() {
        assert!(newer_panel_is_visible(12, 14, true));
        assert!(!newer_panel_is_visible(12, 12, true));
        assert!(!newer_panel_is_visible(12, 13, false));
    }

    #[test]
    fn sequential_paste_uses_the_previous_app_when_dewclip_is_frontmost() {
        let own = 77;
        let previous = 83;
        let foreground = 19;
        assert!(matches!(PasteTarget::select_for_sequential_paste(false, own, own, previous), PasteTarget::PreviousApp(83)));
        assert!(matches!(PasteTarget::select_for_sequential_paste(true, foreground, own, previous), PasteTarget::PreviousApp(83)));
        assert!(matches!(PasteTarget::select_for_sequential_paste(false, foreground, own, previous), PasteTarget::ForegroundApp(19)));
        assert!(matches!(PasteTarget::select_for_sequential_paste(false, 0, own, previous), PasteTarget::ForegroundApp(0)));
    }

    fn run(
        target: AppResult<()>,
        keystroke: AppResult<()>,
    ) -> (AppResult<()>, bool, bool) {
        let sent = Cell::new(false);
        let after_ran = Cell::new(false);
        let result = tauri::async_runtime::block_on(paste_and_then(
            async { target },
            || {
                sent.set(true);
                keystroke
            },
            async {
                after_ran.set(true);
                Ok(())
            },
        ));
        (result, sent.get(), after_ran.get())
    }

    #[test]
    fn nothing_is_deleted_when_the_target_or_keystroke_fails() {
        let (result, sent, after) =
            run(Err(AppError::Validation("paste_target_unavailable".into())), Ok(()));
        assert!(result.is_err());
        assert!(!sent, "no keystroke without a confirmed target");
        assert!(!after, "no delete after paste");

        let (result, sent, after) =
            run(Ok(()), Err(AppError::Internal("paste_keystroke_failed".into())));
        assert!(result.is_err() && sent && !after);

        let (result, sent, after) = run(Ok(()), Ok(()));
        assert!(result.is_ok() && sent && after);
    }

    #[test]
    fn the_keystroke_waits_for_the_target_app() {
        const OWN: u32 = 10;
        assert!(paste_target_ready(42, 42, OWN));
        assert!(!paste_target_ready(42, 43, OWN), "another app is in front");
        assert!(!paste_target_ready(42, OWN, OWN));
        assert!(!paste_target_ready(42, 0, OWN));
        // No target recorded: any other app, never the app itself.
        assert!(paste_target_ready(0, 43, OWN));
        assert!(!paste_target_ready(0, OWN, OWN));
    }

    #[test]
    fn batch_requires_a_known_external_process() {
        assert_eq!(PasteTarget::PreviousApp(0).external_pid(42), None);
        assert_eq!(PasteTarget::ForegroundApp(0).external_pid(42), None);
        assert_eq!(PasteTarget::PreviousApp(42).external_pid(42), None);
        assert_eq!(PasteTarget::ForegroundApp(13).external_pid(42), Some(13));
    }

    #[test]
    fn the_clipboard_is_restored_only_over_the_batch_write() {
        assert!(should_restore_clipboard(Some(20), 20, true));
        assert!(!should_restore_clipboard(Some(20), 21, false));
        assert!(!should_restore_clipboard(Some(20), 21, true));
        assert!(!should_restore_clipboard(Some(20), 20, false));
        assert!(!should_restore_clipboard(None, 20, true));
    }

    #[test]
    fn favorite_copy_and_paste_require_confirmation_for_the_current_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let [first, second, third] = ["first", "second", "third"].map(|name|
            dir.path().join(name).to_string_lossy().into_owned()
        );
        let content = format!("{first}\n{second}\n{third}");
        for copy_only in [true, false] {
            let check = |confirmed: Option<&[String]>| {
                let (request, policy) = super::favorite_paste_options(copy_only, false, confirmed);
                assert_eq!(matches!(request, super::PasteRequest::Copy), copy_only);
                super::inspect_payload_files(&content, "file", policy)
                    .map(|files| files.unwrap().available)
            };
            std::fs::write(&first, "one").unwrap();
            std::fs::write(&second, "two").unwrap();
            let missing = [third.clone()];
            let error = |paths: &[String]| {
                format!("[validation] files_partially_missing {}", serde_json::to_string(paths).unwrap())
            };
            assert_eq!(check(None).unwrap_err().to_string(), error(&missing));
            assert_eq!(check(Some(&missing)).unwrap(), [first.as_str(), second.as_str()]);
            std::fs::remove_file(&second).unwrap();
            let changed = [second.clone(), third.clone()];
            assert_eq!(check(Some(&missing)).unwrap_err().to_string(), error(&changed));
            assert_eq!(check(Some(&changed)).unwrap(), [first.as_str()]);
            std::fs::remove_file(&first).unwrap();
            assert_eq!(check(Some(&changed)).unwrap_err().to_string(), "[validation] file_missing");
        }
    }

    #[test]
    fn partial_files_need_the_current_confirmation_and_keep_the_remaining_order() {
        use super::{inspect_payload_files, should_delete_after_paste, MissingFiles};
        let dir = tempfile::tempdir().unwrap();
        let [first, lost, second] = ["first", "lost", "second"].map(|name|
            dir.path().join(name).to_string_lossy().into_owned()
        );
        std::fs::write(&first, "first").unwrap();
        std::fs::write(&second, "second").unwrap();
        let content = format!("{first}\n{lost}\n{second}");
        let confirmed = [lost.clone()];
        for policy in [MissingFiles::Confirm(Some(&confirmed)), MissingFiles::Skip] {
            let files = inspect_payload_files(&content, "file", policy).unwrap().unwrap();
            assert_eq!(files.available, [first.as_str(), second.as_str()]);
            assert_eq!(files.missing, confirmed);
        }
        std::fs::remove_file(&second).unwrap();
        assert!(inspect_payload_files(&content, "file", MissingFiles::Confirm(Some(&confirmed))).is_err());
        let queued = inspect_payload_files(&content, "file", MissingFiles::Skip).unwrap().unwrap();
        assert_eq!(queued.available, [first]);
        assert_eq!(queued.missing, [lost, second]);
        assert!(!should_delete_after_paste(true, !queued.missing.is_empty()));
        assert!(should_delete_after_paste(true, false));
        assert!(!should_delete_after_paste(false, false));
    }


    #[test]
    fn batch_steps_are_checked_for_missing_files_before_any_write() {
        let root = std::env::temp_dir().join(format!("dewclip-batch-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let image = root.join("img.png");
        std::fs::write(&image, b"png").unwrap();
        let image = image.to_string_lossy().into_owned();
        let gone = root.join("gone.png").to_string_lossy().into_owned();

        assert!(check_payload_files(&image, "image").is_ok());
        assert_eq!(check_payload_files(&gone, "image").unwrap_err().to_string(), "[validation] file_missing");
        let error = check_payload_files(&format!("{gone}\n{image}"), "file").unwrap_err();
        assert!(error.to_string().contains("files_partially_missing"));
        assert_eq!(check_payload_files(&gone, "file").unwrap_err().to_string(), "[validation] file_missing");
        assert!(check_payload_files("data:image/png;base64,AAAA", "image").is_ok());
        assert!(check_payload_files(&gone, "text").is_ok());
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::current_entry_file;

    #[test]
    fn fallback_file_paths_prefer_literal_percent_sequences_then_decode_old_addresses() {
        let tmp = tempfile::tempdir().unwrap();
        let literal = tmp.path().join("满%20减.png");
        let decoded = tmp.path().join("满 减.png");
        let bytes = include_bytes!("../../icons/tray-icon.png");
        std::fs::write(&literal, bytes).unwrap();
        image::RgbImage::new(1, 1).save(&decoded).unwrap();
        let read = || super::resolve_rich_image_fallback_bytes(literal.to_str().unwrap()).unwrap();
        assert_eq!(read(), bytes.as_slice());
        std::fs::remove_file(literal.as_path()).unwrap();
        assert_eq!(read(), std::fs::read(decoded).unwrap());
    }

    #[test]
    fn a_table_keeps_its_html_and_its_separate_pasteboard_image() {
        use base64::Engine;
        let html = "<table><tr><td>A</td><td>B</td></tr></table>";
        let png = super::encode_png_from_rgba(&image::RgbaImage::new(2, 2)).unwrap();
        let url = format!("data:image/png;base64,{}", super::general_purpose::STANDARD.encode(&png));
        let (prepared, image) = super::materialize_rich_html_for_paste(html, Some(&url));
        assert_eq!(prepared, html);
        assert_eq!(image.as_ref(), Some(&png));
        assert_eq!(super::plain_text_from_tabular_html(&prepared).as_deref(), Some("A\tB"));
    }

    #[test]
    fn an_image_saved_under_a_moved_data_folder_pastes_from_this_one() {
        let root = std::env::temp_dir().join(format!("dewclip-paste-file-{}", uuid::Uuid::new_v4()));
        let data_dir = root.join("io.github.rexkev214.dewclip");
        std::fs::create_dir_all(data_dir.join("attachments")).unwrap();
        let moved = data_dir.join("attachments").join("img_1.png");
        std::fs::write(&moved, b"png").unwrap();
        let old_path = root
            .join("Application Support")
            .join("previous-data")
            .join("attachments")
            .join("img_1.png");
        let old_path = old_path.to_string_lossy();
        let moved_path = Some(moved.to_string_lossy().into_owned());

        assert_eq!(current_entry_file("image", &old_path, &data_dir), moved_path);
        assert_eq!(current_entry_file("file", &old_path, &data_dir), moved_path);
        // A file at its stored path keeps the content, and with it the
        // paste's echo hash, as it is.
        let stored = moved.to_string_lossy();
        assert_eq!(current_entry_file("image", &stored, &data_dir), None);
        // Gone from both: the paste reports the missing file as before.
        let gone = old_path.replace("img_1", "img_2");
        assert_eq!(current_entry_file("image", &gone, &data_dir), None);
        // Image data, text and multi-file lists are not looked up.
        assert_eq!(current_entry_file("image", "data:image/png;base64,iVBORw0KGgo=", &data_dir), None);
        assert_eq!(current_entry_file("text", &old_path, &data_dir), None);
        let two_files = format!("{old_path}\n{gone}");
        assert_eq!(current_entry_file("file", &two_files, &data_dir), None);

        std::fs::remove_dir_all(&root).unwrap();
    }
}
