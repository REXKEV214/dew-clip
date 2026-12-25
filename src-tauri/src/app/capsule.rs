//! 复制提示弹窗: a pill at the top of the screen that grows in for a moment
//! after each copy (what, from which app) and shrinks away again.
//!
//! The pill is its own transparent NSPanel ("capsule"), placed once at its
//! full size. Growing and shrinking is a Core Animation mask on the window's
//! content (the glass or black fill and the page): the render server animates
//! it in step with the display, and nothing is laid out again on the way, so
//! there is no stutter. (Resizing the window every frame made the WebView and
//! the glass redraw out of step with the screen.) The page only draws the icon
//! and text and fades them in and out (`capsule.html`, `src/capsule/`).
//!
//! Three looks (`app.capsule_style`):
//! - `glass` 玻璃胶囊: a Liquid Glass pill just under the menu bar.
//! - `black` 黑色胶囊: the same pill, black.
//! - `island` 黑色刘海: black, grown out of the notch on a screen that has
//!   one; elsewhere a black pill at the top edge.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, Once};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use crate::app::appearance::{self, EffectiveTheme};
use crate::app_state::SettingsState;
use crate::domain::models::ClipboardEntry;

pub const LABEL: &str = "capsule";
pub const ENABLED_KEY: &str = "app.capsule_enabled";
pub const STYLE_KEY: &str = "app.capsule_style";
pub const STYLE_GLASS: &str = "glass";
/// 黑色刘海. The value is still `island` so saved settings keep working.
pub const STYLE_ISLAND: &str = "island";
/// 黑色胶囊: the glass pill's shape and place, filled black.
pub const STYLE_BLACK: &str = "black";

pub const DURATION_KEY: &str = "app.capsule_duration_ms";
/// How long the pill stays out after the last copy: the slider's middle.
pub const DEFAULT_DURATION_MS: u64 = 2200;
pub const MIN_DURATION_MS: u64 = 1000;
pub const MAX_DURATION_MS: u64 = 3400;

pub fn normalize_duration(value: &str) -> u64 {
    value
        .trim()
        .parse::<u64>()
        .map(|ms| ms.clamp(MIN_DURATION_MS, MAX_DURATION_MS))
        .unwrap_or(DEFAULT_DURATION_MS)
}
/// The page fades its content out for this long before the pill shrinks.
const CONTENT_FADE_OUT: Duration = Duration::from_millis(140);
/// A paste writes the clipboard too; the capsule is for the user's own copies.
const PREVIEW_CHARS: usize = 64;

pub fn normalize_style(style: &str) -> &'static str {
    match style.trim() {
        STYLE_ISLAND => STYLE_ISLAND,
        STYLE_BLACK => STYLE_BLACK,
        _ => STYLE_GLASS,
    }
}

// ---------------------------------------------------------------------------
// Geometry (AppKit points, origin bottom-left)
// ---------------------------------------------------------------------------

/// The window: a fixed rect in screen points (origin bottom-left).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// The visible part of the window: a rect hanging from the window's top
/// edge, centred, in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mask {
    width: f64,
    height: f64,
    radius: f64,
    opacity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    window: Rect,
    collapsed: Mask,
    expanded: Mask,
    /// Hangs from the notch: only the bottom corners are rounded.
    notch: bool,
    /// Room the page leaves at the top for the notch.
    top_inset: f64,
}

/// What the geometry needs to know about the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ScreenInfo {
    /// Full frame.
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// Top of the visible frame (below the menu bar when it shows).
    visible_top: f64,
    /// Width and height of the camera notch, when the screen has one.
    notch: Option<(f64, f64)>,
}

const PILL_SIZE: (f64, f64) = (340.0, 52.0);
const NOTCH_EXTRA_WIDTH: f64 = 150.0;
const NOTCH_MIN_WIDTH: f64 = 360.0;
const NOTCH_CONTENT_HEIGHT: f64 = 46.0;
const GAP_UNDER_MENU_BAR: f64 = 8.0;
const ISLAND_TOP_GAP: f64 = 6.0;

fn geometry_for(style: &str, screen: ScreenInfo) -> Geometry {
    let cx = screen.x + screen.width / 2.0;
    let screen_top = screen.y + screen.height;
    // A fullscreen app hides the menu bar: then the visible frame reaches the top.
    let menu_bar = (screen_top - screen.visible_top).max(0.0);
    let window = |width: f64, height: f64, top: f64| Rect { x: (cx - width / 2.0).round(), y: top - height, width, height };

    if style == STYLE_ISLAND {
        if let Some((notch_w, notch_h)) = screen.notch {
            let width = (notch_w + NOTCH_EXTRA_WIDTH).max(NOTCH_MIN_WIDTH);
            let height = notch_h + NOTCH_CONTENT_HEIGHT;
            return Geometry {
                window: window(width, height, screen_top),
                // Exactly the notch, so it is hidden in it while it is small.
                collapsed: Mask { width: notch_w, height: notch_h, radius: 8.0, opacity: 1.0 },
                expanded: Mask { width, height, radius: 22.0, opacity: 1.0 },
                notch: true,
                top_inset: notch_h,
            };
        }
        let (w, h) = PILL_SIZE;
        return Geometry {
            window: window(w, h, screen_top - ISLAND_TOP_GAP),
            collapsed: Mask { width: h, height: h, radius: h / 2.0, opacity: 0.0 },
            expanded: Mask { width: w, height: h, radius: h / 2.0, opacity: 1.0 },
            notch: false,
            top_inset: 0.0,
        };
    }

    // 玻璃胶囊 and 黑色胶囊: under the menu bar. A bubble that stretches out
    // into the pill.
    let (w, h) = PILL_SIZE;
    Geometry {
        window: window(w, h, screen_top - menu_bar - GAP_UNDER_MENU_BAR),
        collapsed: Mask { width: h, height: h, radius: h / 2.0, opacity: 0.0 },
        expanded: Mask { width: w, height: h, radius: h / 2.0, opacity: 1.0 },
        notch: false,
        top_inset: 0.0,
    }
}

/// Core Animation curves, as cubic Béziers. Both only slow down into place:
/// no overshoot, nothing to wobble.
#[derive(Debug, Clone, Copy)]
struct Curve {
    duration: Duration,
    points: [f32; 4],
}

const EXPAND: Curve = Curve { duration: Duration::from_millis(460), points: [0.22, 1.0, 0.36, 1.0] };
const COLLAPSE: Curve = Curve { duration: Duration::from_millis(320), points: [0.4, 0.0, 0.2, 1.0] };

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Default)]
struct CapsuleState {
    epoch: u64,
    ready: bool,
    pending: Option<(CapsulePayload, &'static str, u64)>,
    reveal_after_render: Option<Duration>,
    target_denied: bool,
    /// The panel is on screen (growing, shown or shrinking).
    visible: bool,
    /// Shrinking away; a new copy brings it back out.
    hiding: bool,
    /// Bumped by each show and each hide, so an older timer does nothing.
    hide_gen: u64,
    geometry: Option<Geometry>,
    /// Copies while the pill stayed out.
    count: u32,
    /// The look its native views are set up for.
    applied_style: &'static str,
    applied_theme: Option<EffectiveTheme>,
    seq: u64,
}

impl CapsuleState {
    fn reset_window(&mut self) {
        *self = Self { epoch: self.epoch + 1, seq: self.seq + 1, hide_gen: self.hide_gen + 1, ..Self::default() };
    }

    fn page_ready(&mut self, epoch: u64) -> Option<(CapsulePayload, &'static str, u64)> {
        if self.epoch != epoch { return None; }
        self.ready = true;
        self.pending.take()
    }
}

static STATE: LazyLock<Mutex<CapsuleState>> = LazyLock::new(Default::default);

fn state() -> std::sync::MutexGuard<'static, CapsuleState> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// What the page shows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CapsulePayload {
    /// `text` `rich_text` `code` `url` `image` `video` `file`, or `sample`.
    pub kind: String,
    pub preview: String,
    pub app_name: String,
    /// Data URL of the source app's icon.
    pub app_icon: Option<String>,
    /// Thumbnail path of a copied image.
    pub image_path: Option<String>,
    pub file_count: usize,
    pub missing_files: usize,
    pub sequential: Option<SequentialNotice>,
    // Filled in by `present`.
    pub style: String,
    pub theme: EffectiveTheme,
    pub language: String,
    pub count: u32,
    /// The pill has just started growing (content waits for it).
    pub fresh: bool,
    pub seq: u64,
    pub width: f64,
    pub height: f64,
    pub top_inset: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum SequentialNotice {
    Queued { position: usize, new_round: bool },
    Pasted { current: usize, total: usize },
    Done { total: usize },
    RoundDone { total: usize },
    Skipped { remaining: usize, hotkey: Option<String>, round_ended: bool },
    Empty,
    Failed { reason: &'static str },
}

pub(crate) fn first_line_preview(content: &str) -> String {
    let line = content.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let mut preview: String = line.chars().take(PREVIEW_CHARS).collect();
    if line.chars().count() > PREVIEW_CHARS {
        preview.push('…');
    }
    preview
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path.trim())
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.trim().to_string())
}

fn payload_for(app: &AppHandle, entry: &ClipboardEntry) -> CapsulePayload {
    let kind = entry.content_type.clone();
    let mut payload = CapsulePayload {
        kind: kind.clone(),
        app_name: entry.source_app.clone(),
        ..Default::default()
    };
    match kind.as_str() {
        "image" => {
            let path = entry.content.trim();
            if !path.starts_with("data:") && std::path::Path::new(path).is_file() {
                payload.image_path = tauri::async_runtime::block_on(
                    crate::app::commands::thumbnail_cmd::get_image_thumbnail(app.clone(), path.to_owned(),
                        (entry.id < 0).then(|| crate::domain::models::EntryIdentity::from_entry(entry))),
                ).ok().map(|thumbnail| thumbnail.path).or_else(|| Some(path.to_owned()));
            }
        }
        "file" | "video" => {
            let paths: Vec<&str> = entry.content.lines().filter(|line| !line.trim().is_empty()).collect();
            payload.file_count = paths.len().max(1);
            payload.preview = paths.first().map(|path| file_name(path)).unwrap_or_default();
        }
        _ => payload.preview = first_line_preview(&entry.content),
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = entry.source_app_path.as_deref().filter(|path| !path.is_empty()) {
        payload.app_icon = crate::app::commands::system_cmd::icon_cache_dir(app).ok().and_then(|cache| {
            crate::infrastructure::macos_api::apps::get_executable_icon(path, &cache).ok().flatten()
        });
    }
    payload
}

fn language(app: &AppHandle) -> String {
    app.state::<SettingsState>().language.lock().unwrap().clone()
}

/// Called for every recorded copy (pipeline `DistributionStage`).
struct CopyNotification {
    app: AppHandle,
    entry: ClipboardEntry,
    style: &'static str,
    sequence: u64,
    sequential: Option<SequentialNotice>,
}

static COPY_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static PENDING_COPY: (Mutex<Option<CopyNotification>>, Condvar) =
    (Mutex::new(None), Condvar::new());

pub fn notify_copied(app: &AppHandle, entry: &ClipboardEntry) {
    notify_copy(app, entry, None);
}

pub fn notify_sequential_queued(app: &AppHandle, entry: &ClipboardEntry, position: usize, new_round: bool) {
    notify_copy(app, entry, Some(SequentialNotice::Queued { position, new_round }));
}

fn notify_copy(app: &AppHandle, entry: &ClipboardEntry, sequential: Option<SequentialNotice>) {
    let settings = app.state::<SettingsState>();
    if !settings.capsule_enabled.load(Ordering::Relaxed) {
        return;
    }
    let style = normalize_style(&settings.capsule_style.lock().map(|s| s.clone()).unwrap_or_default());
    let mut pending = PENDING_COPY.0.lock().unwrap();
    let sequence = COPY_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    *pending = Some(CopyNotification {
        app: app.clone(),
        entry: entry.clone(),
        style,
        sequence,
        sequential,
    });
    PENDING_COPY.1.notify_one();
    static WORKER: Once = Once::new();
    WORKER.call_once(|| {
        std::thread::spawn(|| loop {
            let ready = PENDING_COPY.0.lock().unwrap();
            let notification = PENDING_COPY
                .1
                .wait_while(ready, |item| item.is_none())
                .unwrap()
                .take()
                .expect("pending copy notification");
            let mut payload = payload_for(&notification.app, &notification.entry);
            payload.sequential = notification.sequential;
            present(
                &notification.app,
                payload,
                notification.style,
                notification.sequence,
            );
        });
    });
}

impl SequentialNotice {
    fn target_denied(&self) -> bool {
        matches!(self, Self::Failed { reason: "target" })
    }
}

pub fn notify_sequential(app: &AppHandle, notice: SequentialNotice, next: Option<(String, String)>, missing_files: usize) {
    if !enabled(app) && !notice.target_denied() {
        use crate::infrastructure::macos_api::window as panel;
        if missing_files == 0 {
            return;
        }
        let visible = if panel::is_clipboard_panel_available(app) {
            panel::is_clipboard_panel_visible()
        } else {
            app.get_webview_window("main").is_some_and(|window| window.is_visible().unwrap_or(false))
        };
        if visible {
            let _ = app.emit_to("main", "sequential-files-missing", missing_files);
        }
        return;
    }
    let style_setting = app.state::<SettingsState>().capsule_style.lock().unwrap().clone();
    let (kind, preview) = next.unwrap_or_default();
    let payload = CapsulePayload { kind, preview, missing_files, sequential: Some(notice), ..Default::default() };
    let sequence = COPY_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    present(app, payload, normalize_style(&style_setting), sequence);
}

/// 设置页: show what the chosen look looks like.
#[tauri::command]
pub fn preview_capsule(app_handle: AppHandle, style: Option<String>) {
    if !enabled(&app_handle) { return; }
    let style = match style {
        Some(style) => normalize_style(&style),
        None => normalize_style(
            &app_handle
                .state::<SettingsState>()
                .capsule_style
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default(),
        ),
    };
    let payload = CapsulePayload {
        kind: "sample".into(),
        app_name: "DewClip".into(),
        ..Default::default()
    };
    let sequence = COPY_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    present(&app_handle, payload, style, sequence);
}

// ---------------------------------------------------------------------------
// Showing and hiding
// ---------------------------------------------------------------------------

fn enabled(app: &AppHandle) -> bool {
    app.state::<SettingsState>().capsule_enabled.load(Ordering::Relaxed)
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

fn emit_show(app: &AppHandle, mut payload: CapsulePayload, style: &str, geometry: Geometry, count: u32, fresh: bool, seq: u64) {
    payload.style = style.to_string();
    payload.theme = appearance::effective_theme(app);
    payload.language = language(app);
    payload.count = count;
    payload.fresh = fresh;
    payload.seq = seq;
    payload.width = geometry.window.width;
    payload.height = geometry.window.height;
    payload.top_inset = geometry.top_inset;
    let _ = app.emit_to(LABEL, "capsule-show", payload);
}

fn present(app: &AppHandle, payload: CapsulePayload, style: &'static str, sequence: u64) {
    let duration = match payload.sequential {
        Some(SequentialNotice::Queued { .. }) | None => show_for(app),
        Some(_) => Duration::from_millis(1_600),
    };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let denied = payload.sequential.as_ref().is_some_and(SequentialNotice::target_denied);
        if (!enabled(&handle) && !denied) || sequence != COPY_SEQUENCE.load(Ordering::SeqCst) {
            return;
        }
        let Some(win) = window(&handle) else {
            let epoch = {
                let mut st = state();
                st.reset_window();
                st.pending = Some((payload, style, sequence));
                st.epoch
            };
            create_window(&handle, epoch);
            return;
        };
        {
            let mut st = state();
            if !st.ready {
                st.pending = Some((payload, style, sequence));
                return;
            }
        }
        let Some(screen) = native::current_screen() else { return };
        let geometry = geometry_for(style, screen);
        appearance::refresh_system_theme(&handle);
        let theme = appearance::effective_theme(&handle);
        let glass_theme = (style == STYLE_GLASS).then_some(theme);

        let mut st = state();
        st.target_denied = denied;
        st.seq += 1;
        let seq = st.seq;
        st.hide_gen += 1;
        let hide_gen = st.hide_gen;
        let restyle = st.applied_style != style || st.applied_theme != glass_theme;
        let warm = st.reveal_after_render.is_none() && st.visible && !st.hiding && !restyle && st.geometry == Some(geometry);
        if warm {
            // Already out: just the new content.
            st.count += 1;
            let count = st.count;
            drop(st);
            emit_show(&handle, payload, style, geometry, count, false, seq);
            schedule_hide(handle, hide_gen, duration);
            return;
        }

        // Shrinking with the same look and place: grow back from where the
        // animation is now. Otherwise start over from the collapsed shape.
        let resume = st.visible && !restyle && st.geometry == Some(geometry);
        st.reveal_after_render = Some(duration);
        st.hiding = false;
        st.count = 1;
        st.geometry = Some(geometry);
        st.applied_style = style;
        st.applied_theme = glass_theme;
        drop(st);

        if restyle {
            native::apply_style(&win, style, theme);
        }
        if !resume {
            native::set_frame(&win, geometry.window);
            native::set_mask(&win, geometry.collapsed, geometry.notch, None);
        }
        emit_show(&handle, payload, style, geometry, 1, true, seq);
    });
}

#[tauri::command]
pub fn capsule_ready(window: WebviewWindow, epoch: u64) {
    if window.label() != LABEL { return; }
    let pending = state().page_ready(epoch);
    if let Some((payload, style, sequence)) = pending {
        present(window.app_handle(), payload, style, sequence);
    }
}

#[tauri::command]
pub fn capsule_rendered(window: WebviewWindow, seq: u64) {
    if window.label() != LABEL { return; }
    let win = window.clone();
    let _ = window.run_on_main_thread(move || {
        let mut st = state();
        if st.seq != seq || (!st.target_denied && !enabled(win.app_handle())) { return; }
        let (Some(duration), Some(geometry)) = (st.reveal_after_render.take(), st.geometry) else { return };
        st.visible = true;
        let hide_gen = st.hide_gen;
        drop(st);
        native::order_front(&win);
        native::set_mask(&win, geometry.expanded, geometry.notch, Some(EXPAND));
        schedule_hide(win.app_handle().clone(), hide_gen, duration);
    });
}

fn capsule_glass_tint(theme: EffectiveTheme) -> (u8, u8, u8, u8) {
    match theme {
        EffectiveTheme::Light => (255, 255, 255, 90),
        EffectiveTheme::Dark => (24, 24, 28, 130),
    }
}

/// Refresh the material behind the existing mask on the main thread.
pub fn refresh_appearance(app: &AppHandle, theme: EffectiveTheme) {
    let Some(win) = window(app) else { return };
    let mut st = state();
    if st.applied_style != STYLE_GLASS || st.applied_theme == Some(theme) {
        return;
    }
    if !st.visible {
        st.applied_theme = None;
        return;
    }
    st.applied_theme = Some(theme);
    drop(st);
    native::apply_style(&win, STYLE_GLASS, theme);
}

fn show_for(app: &AppHandle) -> Duration {
    Duration::from_millis(app.state::<SettingsState>().capsule_duration_ms.load(Ordering::Relaxed))
}

fn schedule_hide(app: AppHandle, hide_gen: u64, duration: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(duration).await;
        begin_hide(app, hide_gen);
    });
}

fn begin_hide(app: AppHandle, hide_gen: u64) {
    {
        let mut st = state();
        if st.hide_gen != hide_gen || !st.visible || st.hiding {
            return;
        }
        st.hiding = true;
    }
    let _ = app.emit_to(LABEL, "capsule-hide", ());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CONTENT_FADE_OUT).await;
        let Some(win) = window(&app) else { return };
        let target = win.clone();
        let _ = win.run_on_main_thread(move || {
            let st = state();
            if st.hide_gen != hide_gen || !st.hiding {
                return;
            }
            let Some(geometry) = st.geometry else { return };
            drop(st);
            native::set_mask(&target, geometry.collapsed, geometry.notch, Some(COLLAPSE));
        });
        // Order it out once the shrink is over, unless a copy brought it back.
        tokio::time::sleep(COLLAPSE.duration + Duration::from_millis(40)).await;
        let Some(win) = window(&app) else { return };
        let target = win.clone();
        let _ = win.run_on_main_thread(move || {
            let mut st = state();
            if st.hide_gen != hide_gen || !st.hiding {
                return;
            }
            st.visible = false;
            st.hiding = false;
            st.count = 0;
            drop(st);
            native::order_out(&target);
            if !enabled(target.app_handle()) {
                dismiss(target.app_handle());
            }
        });
    });
}

/// Release the WebView when copy notices are switched off.
pub fn dismiss(app: &AppHandle) {
    COPY_SEQUENCE.fetch_add(1, Ordering::SeqCst);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if enabled(&handle) { return; }
        state().reset_window();
        if let Some(win) = window(&handle) {
            #[cfg(target_os = "macos")]
            native::prepare_to_destroy(&win);
            if let Err(error) = win.destroy() {
                eprintln!("[capsule] could not destroy window: {error}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
tauri_nspanel::tauri_panel! {
    panel!(CapsulePanel {
        config: {
            is_floating_panel: true,
            can_become_key_window: false,
            can_become_main_window: false
        }
    })
}

/// Above the menu bar (24) and its status items (25), below menus.
const CAPSULE_LEVEL: i32 = 26;

fn create_window(app: &AppHandle, epoch: u64) {
    let built = tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::App("capsule.html".into()))
        .initialization_script(format!("window.__CAPSULE_EPOCH__ = {epoch}"))
        .title("DewClip Capsule")
        .inner_size(PILL_SIZE.0, PILL_SIZE.1)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .accept_first_mouse(false)
        .visible_on_all_workspaces(true)
        .build();
    let win = match built {
        Ok(win) => win,
        Err(error) => {
            eprintln!("[capsule] window failed: {error}");
            return;
        }
    };
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt};
        match win.to_panel::<CapsulePanel>() {
            Ok(panel) => {
                panel.set_level(PanelLevel::Custom(CAPSULE_LEVEL).value());
                panel.set_style_mask(StyleMask::empty().borderless().nonactivating_panel().into());
                panel.set_hides_on_deactivate(false);
                panel.set_ignores_mouse_events(true);
                panel.set_has_shadow(false);
                panel.set_collection_behavior(
                    CollectionBehavior::new()
                        .can_join_all_spaces()
                        .full_screen_auxiliary()
                        .stationary()
                        .ignores_cycle()
                        .into(),
                );
            }
            Err(error) => eprintln!("[capsule] panel conversion failed: {error:?}"),
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::{capsule_glass_tint, Curve, EffectiveTheme, Mask, Rect, ScreenInfo, PILL_SIZE, STYLE_GLASS};
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::CGColor;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use objc2_quartz_core::{CACornerMask, CALayer, CAMediaTimingFunction, CATransaction};
    use tauri::WebviewWindow;

    fn ns_window(win: &WebviewWindow) -> Option<&NSWindow> {
        let pointer = win.ns_window().ok()?;
        if pointer.is_null() {
            return None;
        }
        Some(unsafe { &*(pointer as *const NSWindow) })
    }

    /// The window content's layer: the glass or black fill, and the page.
    fn content_layer(window: &NSWindow) -> Option<Retained<CALayer>> {
        unsafe {
            let ns_window = window as *const NSWindow as *mut AnyObject;
            let content: *mut AnyObject = msg_send![ns_window, contentView];
            if content.is_null() {
                return None;
            }
            let _: () = msg_send![content, setWantsLayer: true];
            msg_send![content, layer]
        }
    }

    fn contains(rect: NSRect, point: NSPoint) -> bool {
        point.x >= rect.origin.x
            && point.x < rect.origin.x + rect.size.width
            && point.y >= rect.origin.y
            && point.y < rect.origin.y + rect.size.height
    }

    /// The screen under the mouse: that's where the user is looking.
    pub fn current_screen() -> Option<ScreenInfo> {
        let mtm = MainThreadMarker::new()?;
        let screens = NSScreen::screens(mtm);
        let mouse = NSEvent::mouseLocation();
        let count = screens.count();
        if count == 0 {
            return None;
        }
        let mut chosen = screens.objectAtIndex(0);
        for index in 0..count {
            let screen = screens.objectAtIndex(index);
            if contains(screen.frame(), mouse) {
                chosen = screen;
                break;
            }
        }
        let frame = chosen.frame();
        let visible = chosen.visibleFrame();
        let insets = chosen.safeAreaInsets();
        let left = chosen.auxiliaryTopLeftArea();
        let right = chosen.auxiliaryTopRightArea();
        let notch = if insets.top > 0.0 && left.size.width > 0.0 && right.size.width > 0.0 {
            let width = frame.size.width - left.size.width - right.size.width;
            (width > 0.0).then_some((width, insets.top))
        } else {
            None
        };
        Some(ScreenInfo {
            x: frame.origin.x,
            y: frame.origin.y,
            width: frame.size.width,
            height: frame.size.height,
            visible_top: visible.origin.y + visible.size.height,
            notch,
        })
    }

    pub fn set_frame(win: &WebviewWindow, rect: Rect) {
        let Some(window) = ns_window(win) else { return };
        let frame = NSRect::new(NSPoint::new(rect.x, rect.y), NSSize::new(rect.width, rect.height));
        window.setFrame_display(frame, true);
        window.setAlphaValue(1.0);
    }

    /// Moves the mask to `mask`: at once (`curve` None), or animated by Core
    /// Animation from wherever it is on screen right now. Main thread only.
    pub fn set_mask(win: &WebviewWindow, mask: Mask, notch: bool, curve: Option<Curve>) {
        let Some(window) = ns_window(win) else { return };
        let Some(layer) = content_layer(window) else { return };
        let bounds = layer.bounds();
        let flipped = layer.contentsAreFlipped();

        let layer_mask = match layer.mask() {
            Some(existing) => existing,
            None => {
                let created = CALayer::new();
                let opaque = CGColor::new_generic_gray(0.0, 1.0);
                created.setBackgroundColor(Some(&opaque));
                unsafe { layer.setMask(Some(&created)) };
                created
            }
        };

        CATransaction::begin();
        let curve = curve.filter(|_| !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion());
        match curve {
            None => CATransaction::setDisableActions(true),
            Some(curve) => {
                // Start from what is on screen, so a shrink turned back into a
                // grow carries on smoothly instead of jumping.
                if let Some(shown) = unsafe { layer_mask.presentationLayer() } {
                    CATransaction::setDisableActions(true);
                    layer_mask.setBounds(shown.bounds());
                    layer_mask.setPosition(shown.position());
                    layer_mask.setCornerRadius(shown.cornerRadius());
                    layer_mask.setOpacity(shown.opacity());
                    CATransaction::setDisableActions(false);
                }
                let [a, b, c, d] = curve.points;
                let timing = CAMediaTimingFunction::functionWithControlPoints(a, b, c, d);
                CATransaction::setAnimationDuration(curve.duration.as_secs_f64());
                CATransaction::setAnimationTimingFunction(Some(&timing));
            }
        }
        // Hangs from the top edge of the window, centred.
        layer_mask.setAnchorPoint(CGPoint::new(0.5, if flipped { 0.0 } else { 1.0 }));
        layer_mask.setPosition(CGPoint::new(
            bounds.size.width / 2.0,
            if flipped { 0.0 } else { bounds.size.height },
        ));
        layer_mask.setBounds(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(mask.width, mask.height)));
        layer_mask.setCornerRadius(mask.radius.min(mask.height / 2.0));
        layer_mask.setMaskedCorners(if notch {
            // The two corners at the bottom of the screen.
            if flipped {
                CACornerMask::LayerMinXMaxYCorner | CACornerMask::LayerMaxXMaxYCorner
            } else {
                CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner
            }
        } else {
            CACornerMask::LayerMinXMinYCorner
                | CACornerMask::LayerMaxXMinYCorner
                | CACornerMask::LayerMinXMaxYCorner
                | CACornerMask::LayerMaxXMaxYCorner
        });
        layer_mask.setOpacity(mask.opacity);
        CATransaction::commit();
    }

    /// Native views for a look: Liquid Glass (frosted glass before macOS 26),
    /// or a black fill. The mask cuts the pill out of either. Main thread only.
    pub fn apply_style(win: &WebviewWindow, style: &str, theme: EffectiveTheme) {
        use window_vibrancy::{
            apply_liquid_glass, apply_vibrancy, clear_liquid_glass, clear_vibrancy, LiquidGlassOptions,
            NSGlassEffectViewStyle, NSVisualEffectMaterial, NSVisualEffectState,
        };
        let Some(window) = ns_window(win) else { return };
        let _ = clear_liquid_glass(win);
        let _ = clear_vibrancy(win);
        let Some(layer) = content_layer(window) else { return };
        if style != STYLE_GLASS {
            let black = CGColor::new_generic_gray(0.0, 1.0);
            layer.setBackgroundColor(Some(&black));
            return;
        }
        layer.setBackgroundColor(None);
        let radius = PILL_SIZE.1 / 2.0;
        // The pill sits on whatever is under the menu bar: keep some tint so
        // the text stays readable.
        let options = LiquidGlassOptions::new(NSGlassEffectViewStyle::Regular)
            .radius(radius)
            .opaque(false)
            .tint_color(capsule_glass_tint(theme));
        if apply_liquid_glass(win, options).is_err() {
            let _ = apply_vibrancy(
                win,
                NSVisualEffectMaterial::Popover,
                Some(NSVisualEffectState::Active),
                Some(radius),
            );
        }
    }

    pub fn prepare_to_destroy(win: &WebviewWindow) {
        use tauri::Manager;
        use tauri_nspanel::ManagerExt;
        // Detach the glass view's KVO observers while the window is still a panel.
        let _ = window_vibrancy::clear_liquid_glass(win);
        let _ = window_vibrancy::clear_vibrancy(win);
        if let Ok(panel) = win.app_handle().get_webview_panel(super::LABEL) {
            panel.to_window();
            // Tao retains and releases its own native window.
            if let Some(window) = ns_window(win) {
                unsafe { window.setReleasedWhenClosed(false) };
            }
        }
    }

    pub fn order_front(win: &WebviewWindow) {
        if let Some(window) = ns_window(win) {
            window.orderFrontRegardless();
        }
    }

    pub fn order_out(win: &WebviewWindow) {
        if let Some(window) = ns_window(win) {
            window.orderOut(None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod native {
    use super::{Curve, EffectiveTheme, Mask, Rect, ScreenInfo};
    use tauri::WebviewWindow;
    pub fn current_screen() -> Option<ScreenInfo> {
        None
    }
    pub fn set_frame(_: &WebviewWindow, _: Rect) {}
    pub fn set_mask(_: &WebviewWindow, _: Mask, _: bool, _: Option<Curve>) {}
    pub fn apply_style(_: &WebviewWindow, _: &str, _: EffectiveTheme) {}
    pub fn order_front(_: &WebviewWindow) {}
    pub fn order_out(_: &WebviewWindow) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_blocked_paste_target_needs_a_notice_when_copy_notices_are_off() {
        assert!(SequentialNotice::Failed { reason: "target" }.target_denied());
        assert!(!SequentialNotice::Failed { reason: "modifiers" }.target_denied());
        assert!(!SequentialNotice::Empty.target_denied());
    }

    #[test]
    fn a_new_capsule_only_replays_pending_content_to_its_own_page() {
        let mut st = CapsuleState::default();
        st.reset_window();
        let old = st.epoch;
        st.pending = Some((CapsulePayload::default(), STYLE_GLASS, 1));
        st.reset_window();
        assert!(st.pending.is_none());
        st.pending = Some((CapsulePayload::default(), STYLE_GLASS, 2));
        assert!(st.page_ready(old).is_none());
        assert!(!st.ready);
        assert_eq!(st.page_ready(st.epoch).unwrap().2, 2);
        assert!(st.ready);
        assert!(st.page_ready(st.epoch).is_none());
    }

    #[test]
    fn glass_capsule_tint_matches_the_effective_theme() {
        assert_eq!(capsule_glass_tint(EffectiveTheme::Light), (255, 255, 255, 90));
        assert_eq!(capsule_glass_tint(EffectiveTheme::Dark), (24, 24, 28, 130));
    }

    fn screen(notch: Option<(f64, f64)>) -> ScreenInfo {
        ScreenInfo { x: 0.0, y: 0.0, width: 1512.0, height: 982.0, visible_top: 982.0 - 37.0, notch }
    }

    #[test]
    fn unknown_styles_fall_back_to_glass() {
        assert_eq!(normalize_style("island"), STYLE_ISLAND);
        assert_eq!(normalize_style("black"), STYLE_BLACK);
        assert_eq!(normalize_style(" glass "), STYLE_GLASS);
        assert_eq!(normalize_style(""), STYLE_GLASS);
        assert_eq!(normalize_style("neon"), STYLE_GLASS);
    }

    #[test]
    fn pills_hang_under_the_menu_bar_in_the_middle() {
        for style in [STYLE_GLASS, STYLE_BLACK] {
            let g = geometry_for(style, screen(Some((200.0, 37.0))));
            assert_eq!(g.window.x + g.window.width / 2.0, 756.0);
            assert_eq!(g.window.y + g.window.height, 982.0 - 37.0 - GAP_UNDER_MENU_BAR);
            assert_eq!(g.expanded.width, g.window.width);
            assert!(!g.notch);
            assert_eq!(g.collapsed.opacity, 0.0);
        }
    }

    #[test]
    fn notch_style_grows_out_of_the_notch() {
        let g = geometry_for(STYLE_ISLAND, screen(Some((200.0, 37.0))));
        assert!(g.notch);
        assert_eq!(g.top_inset, 37.0);
        assert_eq!(g.window.y + g.window.height, 982.0);
        assert_eq!((g.collapsed.width, g.collapsed.height), (200.0, 37.0));
        assert_eq!(g.collapsed.opacity, 1.0, "it hides inside the notch, no fade");
        assert_eq!((g.expanded.width, g.expanded.height), (g.window.width, g.window.height));
    }

    #[test]
    fn notch_style_without_a_notch_is_a_pill_at_the_top() {
        let g = geometry_for(STYLE_ISLAND, screen(None));
        assert!(!g.notch);
        assert_eq!(g.top_inset, 0.0);
        assert_eq!(g.window.y + g.window.height, 982.0 - ISLAND_TOP_GAP);
    }

    #[test]
    fn stay_time_is_kept_on_the_slider() {
        assert_eq!(normalize_duration("2200"), 2200);
        assert_eq!(normalize_duration("10"), MIN_DURATION_MS);
        assert_eq!(normalize_duration("99999"), MAX_DURATION_MS);
        assert_eq!(normalize_duration("x"), DEFAULT_DURATION_MS);
        assert_eq!(DEFAULT_DURATION_MS, (MIN_DURATION_MS + MAX_DURATION_MS) / 2);
    }

    #[test]
    fn previews_take_the_first_line_and_are_cut() {
        assert_eq!(first_line_preview("\n  hello \nworld"), "hello");
        let long = "字".repeat(80);
        let preview = first_line_preview(&long);
        assert_eq!(preview.chars().count(), PREVIEW_CHARS + 1);
        assert!(preview.ends_with('…'));
        assert_eq!(file_name("/Users/a/Desktop/报告.pdf"), "报告.pdf");
    }
}

