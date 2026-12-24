use crate::app::capsule::{self, SequentialNotice};
use crate::app::commands::hotkey_cmd::{
    registered_sequential_hotkey, sync_registered_hotkeys_on_main_thread,
};
use crate::app_state::{
    PasteQueue, PasteQueueState, SequentialItem, SequentialSessionKind, SequentialSource,
    SessionHistory, SettingsState,
};
use crate::database::{is_text_type, DbState};
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::error::{AppError, AppResult};
use crate::infrastructure::macos_api::{clipboard as native, clipboard::OneShotClipboard, permissions, window};
use crate::infrastructure::repository::clipboard_repo::{ClipboardRepository, PasteHistoryChange};
use crate::services::clipboard_ops::{
    self, paste_format::PasteRequest, MissingFiles, PasteDestination, PasteMode, PasteTarget, PASTE_LOCK,
};
use crate::services::recording_pause::wall_clock_ms;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const IDLE_TIMEOUT_MS: i64 = 15 * 60 * 1000;
const IDLE_CHECK_INTERVAL_MS: i64 = 30_000;
const MAX_LINES: usize = 500;

fn split_lines(entry: &ClipboardEntry) -> AppResult<Vec<&str>> {
    if !is_text_type(&entry.content_type) {
        return Err(AppError::Validation("content_unavailable".into()));
    }
    let lines: Vec<_> = entry.content.split(['\r', '\n'])
        .filter(|line| !line.trim().is_empty())
        .take(MAX_LINES + 1)
        .collect();
    match lines.len() {
        0 | 1 => Err(AppError::Validation("sequential_lines_too_few".into())),
        2..=MAX_LINES => Ok(lines),
        _ => Err(AppError::Validation("sequential_lines_too_many".into())),
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SequentialQueueSnapshot {
    pub kind: SequentialSessionKind,
    pub items: Vec<SequentialItem>,
    pub pasted_in_round: usize,
    pub round_total: usize,
}

impl PasteQueueState {
    pub fn has_items(&self) -> bool {
        self.kind != SequentialSessionKind::Inactive && !self.items.is_empty()
    }

    fn snapshot(&self) -> SequentialQueueSnapshot {
        SequentialQueueSnapshot {
            kind: self.kind,
            items: self.items.iter().cloned().collect(),
            pasted_in_round: self.pasted_in_round,
            round_total: self.round_total,
        }
    }

    fn clear(&mut self) {
        self.items.clear();
        self.round_total = 0;
        self.pasted_in_round = 0;
        self.last_paste_at = None;
    }

    fn end(&mut self) {
        self.clear();
        self.kind = SequentialSessionKind::Inactive;
    }

    fn begin_one_shot(&mut self, clipboard: OneShotClipboard) {
        self.clear();
        self.kind = SequentialSessionKind::OneShot;
        self.recording_since = None;
        self.one_shot_clipboard = Some(clipboard);
    }

    fn stop_collecting(&mut self) -> Option<()> {
        if self.kind != SequentialSessionKind::Recording || self.items.is_empty() {
            return None;
        }
        self.kind = SequentialSessionKind::OneShot;
        self.recording_since = None;
        Some(())
    }

    fn push(&mut self, entry: &ClipboardEntry) {
        self.next_item_id += 1;
        let kind = entry.content_type.as_str();
        let preview = match kind {
            "file" | "video" => entry
                .content
                .lines()
                .find_map(|path| std::path::Path::new(path.trim()).file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "image" => String::new(),
            _ => capsule::first_line_preview(&entry.preview),
        };
        self.items.push_back(SequentialItem {
            queue_id: self.next_item_id,
            source: SequentialSource::History { identity: EntryIdentity::from_entry(entry) },
            content_type: entry.content_type.clone(),
            preview,
            media_path: (matches!(kind, "image" | "video") && !entry.content.starts_with("data:"))
                .then(|| entry.content.clone()),
            timestamp: entry.timestamp,
        });
        self.round_total += 1;
    }

    fn push_lines(&mut self, lines: &[&str], timestamp: i64) {
        for &text in lines {
            self.next_item_id += 1;
            self.items.push_back(SequentialItem {
                queue_id: self.next_item_id,
                source: SequentialSource::Line { text: text.into() },
                content_type: "text".into(),
                preview: capsule::first_line_preview(text),
                media_path: None,
                timestamp,
            });
        }
        self.round_total += lines.len();
    }

    fn collect(&mut self, entry: &ClipboardEntry, captured_at: Instant) -> Option<bool> {
        if self.kind != SequentialSessionKind::Recording || captured_at < self.recording_since? {
            return None;
        }
        let new_round = self
            .last_paste_at
            .is_some_and(|pasted_at| captured_at >= pasted_at);
        if new_round {
            self.clear();
        }
        self.push(entry);
        Some(new_round)
    }

    fn consume_head(&mut self, pasted_at: Option<Instant>) {
        self.items.pop_front();
        if let Some(pasted_at) = pasted_at {
            self.last_paste_at = Some(pasted_at);
            self.pasted_in_round += 1;
        } else {
            self.round_total -= 1;
        }
    }

    fn finish_step(
        &mut self,
        pasted_at: Option<Instant>,
        deleted: Option<EntryIdentity>,
        skip_hotkey: Option<String>,
    ) -> SequentialNotice {
        self.consume_head(pasted_at);
        if let Some(source) = deleted {
            self.remove_history(|identity| identity == source);
        }
        if pasted_at.is_none() {
            let remaining = self.items.len();
            SequentialNotice::Skipped {
                remaining,
                hotkey: skip_hotkey.filter(|_| remaining > 0),
                round_ended: remaining == 0 && self.kind == SequentialSessionKind::OneShot,
            }
        } else if !self.items.is_empty() {
            SequentialNotice::Pasted {
                current: self.pasted_in_round,
                total: self.round_total,
            }
        } else if self.kind == SequentialSessionKind::OneShot {
            SequentialNotice::Done {
                total: self.pasted_in_round,
            }
        } else {
            SequentialNotice::RoundDone {
                total: self.pasted_in_round,
            }
        }
    }

    fn remove_where(&mut self, matches: impl Fn(&SequentialItem) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain(|item| !matches(item));
        self.round_total -= before - self.items.len();
        before != self.items.len()
    }

    fn remove_history(&mut self, matches: impl Fn(EntryIdentity) -> bool) -> bool {
        self.remove_where(|item| item.source.identity().is_some_and(&matches))
    }

    fn reorder(&mut self, ids: &[u64]) -> bool {
        if ids.len() != self.items.len() {
            return false;
        }
        let mut by_id: HashMap<_, _> = self
            .items
            .iter()
            .map(|item| (item.queue_id, item))
            .collect();
        let ordered: Option<VecDeque<_>> = ids.iter().map(|id| by_id.remove(id).cloned()).collect();
        if let Some(ordered) = ordered {
            self.items = ordered;
            true
        } else {
            false
        }
    }

    fn end_if_finished(&mut self) -> Option<OneShotClipboard> {
        if self.kind == SequentialSessionKind::OneShot && self.items.is_empty() {
            self.end();
        }
        if self.kind == SequentialSessionKind::Inactive {
            self.recording_since = None;
            self.one_shot_clipboard.take()
        } else {
            None
        }
    }

    fn expire_if_idle(&mut self, generation: Option<u64>, now: i64) -> Option<()> {
        if generation.is_some_and(|expected| expected != self.idle_generation)
            || self.idle_deadline_ms.is_none_or(|deadline| now < deadline)
        {
            return None;
        }
        self.end();
        Some(())
    }

    fn idle_check_delay(&self, generation: u64, now: i64) -> Option<Duration> {
        if self.idle_generation != generation {
            return None;
        }
        self.idle_deadline_ms.map(|deadline| {
            Duration::from_millis((deadline - now).clamp(0, IDLE_CHECK_INTERVAL_MS) as u64)
        })
    }
}

#[tauri::command]
pub fn get_sequential_queue(state: State<'_, PasteQueue>) -> SequentialQueueSnapshot {
    state.0.lock().unwrap().snapshot()
}

/// Queue mutations are serialized by PASTE_LOCK, including capture and history deletion.
fn update<R>(
    app: &AppHandle,
    change: impl FnOnce(&mut PasteQueueState) -> Option<R>,
) -> Option<(R, Option<OneShotClipboard>)> {
    let state = app.state::<PasteQueue>();
    let mut queue = state.0.lock().unwrap();
    let previous_kind = queue.kind;
    let had_items = queue.has_items();
    let result = change(&mut queue)?;
    let clipboard = queue.end_if_finished();
    let snapshot = queue.snapshot();
    let has_items = queue.has_items();
    let idle = snapshot.kind == SequentialSessionKind::Recording && !has_items;
    queue.idle_deadline_ms = idle.then(|| wall_clock_ms() + IDLE_TIMEOUT_MS);
    queue.idle_generation += 1;
    let generation = queue.idle_generation;
    drop(queue);

    if had_items != has_items {
        sync_registered_hotkeys_on_main_thread(app);
    }
    crate::app::tray::refresh_tray(app);
    let kind = snapshot.kind;
    let _ = app.emit("sequential-queue-changed", snapshot);
    if kind == SequentialSessionKind::Inactive && previous_kind != kind {
        let _ = app.emit("queue-finished", ());
    }
    if idle {
        start_idle_timer(app.clone(), generation);
    }
    Some((result, clipboard))
}

fn start_idle_timer(app: AppHandle, generation: u64) {
    tauri::async_runtime::spawn(async move {
        loop {
            let delay = {
                let state = app.state::<PasteQueue>();
                let queue = state.0.lock().unwrap();
                queue.idle_check_delay(generation, wall_clock_ms())
            };
            let Some(delay) = delay else { return };
            tokio::time::sleep(delay).await;
            let _guard = PASTE_LOCK.lock().await;
            if update(&app, |queue| {
                queue.expire_if_idle(Some(generation), wall_clock_ms())
            })
            .is_some()
            {
                return;
            }
        }
    });
}

pub async fn check_idle_after_wake(app: AppHandle) {
    let _guard = PASTE_LOCK.lock().await;
    if app.try_state::<PasteQueue>().is_some() {
        update(&app, |queue| queue.expire_if_idle(None, wall_clock_ms()));
    }
}

async fn restore(clipboard: Option<OneShotClipboard>) -> AppResult<()> {
    let Some(clipboard) = clipboard.filter(OneShotClipboard::has_written) else {
        return Ok(());
    };
    tokio::time::sleep(Duration::from_millis(clipboard_ops::BATCH_RESTORE_DELAY_MS)).await;
    clipboard.restore().map_err(AppError::Internal)
}

fn get_entry(app: &AppHandle, identity: EntryIdentity) -> AppResult<Option<ClipboardEntry>> {
    let entry = if identity.id < 0 {
        app.state::<SessionHistory>()
            .0
            .read()
            .unwrap()
            .iter()
            .find(|entry| identity.matches(entry))
            .cloned()
    } else {
        app.state::<DbState>()
            .repo
            .get_entry_by_id(identity.id)?
            .filter(|entry| identity.matches(entry))
    };
    Ok(entry.map(|mut entry| {
        entry.content =
            clipboard_ops::with_current_entry_file(app, &entry.content_type, entry.content);
        entry
    }))
}

fn require_entry(app: &AppHandle, identity: EntryIdentity) -> AppResult<ClipboardEntry> {
    get_entry(app, identity)?.ok_or_else(|| AppError::Validation("content_unavailable".into()))
}

#[tauri::command]
pub async fn start_sequential_session(app: AppHandle) {
    let _guard = PASTE_LOCK.lock().await;
    update(&app, |queue| {
        if queue.kind != SequentialSessionKind::Inactive {
            return None;
        }
        queue.kind = SequentialSessionKind::Recording;
        queue.recording_since = Some(Instant::now());
        Some(())
    });
}

async fn prepare_one_shot(app: &AppHandle, generation: u64) -> AppResult<OneShotClipboard> {
    let clipboard = OneShotClipboard::capture()
        .ok_or_else(|| AppError::Validation("clipboard_snapshot_failed".into()))?;
    if !crate::WINDOW_PINNED.load(Ordering::Relaxed) {
        clipboard_ops::focus_for_paste(app, generation, PasteTarget::previous_app()).await?;
        crate::NAVIGATION_ENABLED.store(false, Ordering::Relaxed);
    }
    Ok(clipboard)
}

#[tauri::command]
pub async fn start_sequential_from_entries(
    app: AppHandle,
    entries: Vec<EntryIdentity>,
) -> AppResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let generation = window::panel_generation();
    let _guard = PASTE_LOCK.lock().await;
    let entries = entries
        .into_iter()
        .map(|identity| require_entry(&app, identity))
        .collect::<AppResult<Vec<_>>>()?;
    if let Some(((), clipboard)) = update(&app, |queue| {
        (queue.kind == SequentialSessionKind::OneShot).then(|| queue.end())
    }) {
        restore(clipboard).await?;
    }
    let clipboard = prepare_one_shot(&app, generation).await?;
    update(&app, |queue| {
        queue.begin_one_shot(clipboard);
        for entry in &entries {
            queue.push(entry);
        }
        Some(())
    });
    Ok(())
}

#[tauri::command]
pub async fn start_sequential_from_lines(app: AppHandle, entry: EntryIdentity) -> AppResult<()> {
    let generation = window::panel_generation();
    let _guard = PASTE_LOCK.lock().await;
    let entry = crate::infrastructure::encryption::read_with_key(|| require_entry(&app, entry))
        .map_err(|_| AppError::Validation("content_unavailable".into()))?;
    let lines = split_lines(&entry)?;
    let kind = app.state::<PasteQueue>().0.lock().unwrap().kind;
    let clipboard = if kind == SequentialSessionKind::Inactive {
        Some(prepare_one_shot(&app, generation).await?)
    } else {
        None
    };
    update(&app, |queue| {
        if let Some(clipboard) = clipboard {
            queue.begin_one_shot(clipboard);
        }
        queue.push_lines(&lines, entry.timestamp);
        Some(())
    });
    Ok(())
}

#[tauri::command]
pub async fn stop_sequential_collection(app: AppHandle) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    update(&app, PasteQueueState::stop_collecting)
        .ok_or_else(|| AppError::Validation("sequential_queue_changed".into()))?;
    Ok(())
}

#[tauri::command]
pub async fn stop_sequential_session(app: AppHandle) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    if let Some(((), clipboard)) = update(&app, |queue| {
        if queue.kind == SequentialSessionKind::Inactive {
            return None;
        }
        queue.end();
        Some(())
    }) {
        restore(clipboard).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn enqueue_sequential_entry(app: AppHandle, entry: EntryIdentity) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    let entry = require_entry(&app, entry)?;
    update(&app, |queue| {
        if queue.kind == SequentialSessionKind::Inactive {
            return None;
        }
        queue.push(&entry);
        Some(())
    })
    .ok_or_else(|| AppError::Validation("sequential_inactive".into()))?;
    Ok(())
}

#[tauri::command]
pub async fn remove_sequential_entry(app: AppHandle, queue_id: u64) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    if let Some(((), clipboard)) = update(&app, |queue| {
        queue
            .remove_where(|item| item.queue_id == queue_id)
            .then_some(())
    }) {
        restore(clipboard).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn reorder_sequential_queue(app: AppHandle, queue_ids: Vec<u64>) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    update(&app, |queue| {
        (queue.has_items() && queue.reorder(&queue_ids)).then_some(())
    })
    .ok_or_else(|| AppError::Validation("sequential_queue_changed".into()))?;
    Ok(())
}

#[tauri::command]
pub async fn clear_sequential_queue(app: AppHandle) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    if let Some(((), clipboard)) = update(&app, |queue| {
        if !queue.has_items() {
            return None;
        }
        queue.clear();
        Some(())
    }) {
        restore(clipboard).await?;
    }
    Ok(())
}

/// Callers hold PASTE_LOCK from the history change through queue reconciliation.
pub async fn remove_deleted_items(app: &AppHandle, matches: impl Fn(EntryIdentity) -> bool) {
    if let Some(((), clipboard)) = update(app, |queue| {
        queue.remove_history(matches).then_some(())
    }) {
        if let Err(error) = restore(clipboard).await {
            crate::error!("Restoring the clipboard: {error}");
        }
    }
}

pub async fn prune_deleted_items(app: &AppHandle) -> AppResult<()> {
    let identities: Vec<_> = app
        .state::<PasteQueue>()
        .0
        .lock()
        .unwrap()
        .items
        .iter()
        .filter_map(|item| item.source.identity())
        .collect();
    let mut missing = HashSet::new();
    for identity in identities {
        if get_entry(app, identity)?.is_none() {
            missing.insert(identity);
        }
    }
    remove_deleted_items(app, |identity| missing.contains(&identity)).await;
    Ok(())
}

pub async fn reconcile_history(
    app: &AppHandle,
    source: EntryIdentity,
    replacement: Option<EntryIdentity>,
    deleted: &[EntryIdentity],
) {
    if let Some(((), clipboard)) = update(app, |queue| {
        let mut changed = false;
        if let Some(saved) = replacement {
            for item in queue
                .items
                .iter_mut()
                .filter(|item| item.source.identity() == Some(source))
            {
                item.source = SequentialSource::History { identity: saved };
                changed = true;
            }
        }
        let removed = queue.remove_history(|identity| deleted.contains(&identity));
        (changed || removed).then_some(())
    }) {
        if let Err(error) = restore(clipboard).await {
            crate::error!("Restoring the clipboard: {error}");
        }
    }
}

pub fn on_captured(
    app: &AppHandle,
    entry: &ClipboardEntry,
    captured_at: Instant,
    deleted: &[EntryIdentity],
) -> bool {
    let state = app.state::<PasteQueue>();
    if deleted.is_empty() && state.0.lock().unwrap().kind != SequentialSessionKind::Recording {
        return false;
    }
    let _guard = PASTE_LOCK.blocking_lock();
    let identity = EntryIdentity::from_entry(entry);
    let recording = state.0.lock().unwrap().kind == SequentialSessionKind::Recording;
    let still_exists = if recording && !deleted.contains(&identity) {
        match get_entry(app, identity) {
            Ok(current) => current.is_some(),
            Err(error) => {
                crate::error!("Checking the captured sequential entry: {error}");
                false
            }
        }
    } else {
        false
    };
    let change = update(app, |queue| {
        let removed = queue.remove_history(|identity| deleted.contains(&identity));
        if still_exists {
            if let Some(new_round) = queue.collect(entry, captured_at) {
                return Some(Some((queue.items.len(), new_round)));
            }
        }
        removed.then_some(None)
    });
    let Some((queued, clipboard)) = change else {
        return false;
    };
    if let Some(clipboard) = clipboard {
        if let Err(error) = tauri::async_runtime::block_on(restore(Some(clipboard))) {
            crate::error!("Restoring the clipboard: {error}");
        }
    }
    if let Some((position, new_round)) = queued {
        capsule::notify_sequential_queued(app, entry, position, new_round);
        return true;
    }
    false
}

#[tauri::command]
pub async fn paste_next_step(app: AppHandle) -> AppResult<()> {
    let generation = window::panel_generation();
    let destination = clipboard_ops::resolve_paste_application();
    let _guard = PASTE_LOCK.lock().await;
    let result = paste_next(&app, &destination, generation).await;
    if let Err(error) = &result {
        let reason = match error {
            AppError::Validation(reason) if reason == "accessibility_permission_required" => {
                if permissions::PermissionPage::current() == permissions::PermissionPage::ProtectionOverride {
                    PasteDestination::notify_if_missing(&app);
                    if window::is_clipboard_panel_visible() {
                        let _ = app.emit_to("main", "sequential-permission-denied", destination.name());
                    } else {
                        let message = crate::app::tray::paste_denied_notice(&app, destination.name())?;
                        capsule::notify_sequential(&app, SequentialNotice::Failed { reason: "target" },
                            Some((String::new(), message)), 0);
                    }
                    return result;
                }
                "permission"
            }
            AppError::Validation(reason) if reason == "sequential_release_modifiers" => "modifiers",
            _ => "paste",
        };
        capsule::notify_sequential(&app, SequentialNotice::Failed { reason }, None, 0);
    }
    result
}

async fn paste_next(app: &AppHandle, destination: &PasteDestination, generation: u64) -> AppResult<()> {
    let state = app.state::<PasteQueue>();
    let Some(source) = state
        .0
        .lock()
        .unwrap()
        .items
        .front()
        .map(|item| item.source.clone())
    else {
        capsule::notify_sequential(app, SequentialNotice::Empty, None, 0);
        return Ok(());
    };

    if let Err(error) = destination.require_permission() {
        if permissions::PermissionPage::current() != permissions::PermissionPage::ProtectionOverride {
            if !window::is_clipboard_panel_visible() {
                permissions::prompt_accessibility_permission();
            }
            return Err(destination.permission_error(app, false));
        }
        return Err(error);
    }

    if let Some((after, missing)) = prepare_queued_paste(app, &state, &source, destination, generation).await? {
        return clipboard_ops::paste_to_target_and_then(destination, after, PasteMode::Sequential, async {
            finish_queue_step(app, &state, source.identity(), Some(Instant::now()), missing).await
        }).await;
    }
    finish_queue_step(app, &state, source.identity(), None, 0).await
}

async fn prepare_queued_paste(
    app: &AppHandle, state: &PasteQueue, source: &SequentialSource, destination: &PasteDestination, generation: u64,
) -> AppResult<Option<(isize, usize)>> {
    let entry;
    let (content, kind, html) = match source {
        SequentialSource::History { identity } => {
            let Some(stored) = get_entry(app, *identity)? else { return Ok(None) };
            entry = stored;
            (entry.content.as_str(), entry.content_type.as_str(), entry.html_content.as_deref())
        }
        SequentialSource::Line { text } => (text.as_ref(), "text", None),
    };
    if clipboard_ops::inspect_payload_files(content, kind, MissingFiles::Skip).is_err() {
        return Ok(None);
    }
    let target = destination.target;
    if matches!(target, PasteTarget::PreviousApp(_)) {
        clipboard_ops::focus_for_paste(app, generation, target).await?;
    }
    clipboard_ops::ensure_paste_target_frontmost(target).await?;
    PasteMode::Sequential.wait_for_modifiers().await?;
    // PASTE_LOCK 串行处理队列变动。读取剪贴板期间仍可查询队列快照。
    let mut clipboard = state.0.lock().unwrap().one_shot_clipboard.take();
    let mut before = None;
    let prepared = clipboard_ops::prepare_clipboard_payload(
        &app.state::<DbState>(),
        destination,
        PasteRequest::Sequential,
        content,
        kind,
        html,
        MissingFiles::Skip,
        || {
            destination.before_write()?;
            if let Some(clipboard) = clipboard.as_mut() {
                before = Some(clipboard.before_write()
                    .ok_or_else(|| AppError::Validation("clipboard_snapshot_failed".into()))?);
            }
            Ok(())
        },
    );
    let after = native::change_count();
    if let (Some(clipboard), Some(before)) = (clipboard.as_mut(), before) {
        clipboard.note_write(before);
    }
    state.0.lock().unwrap().one_shot_clipboard = clipboard;
    match prepared {
        Ok(missing) => Ok(Some((after, missing))),
        Err(AppError::Validation(code)) if code == "file_missing" => Ok(None),
        Err(error) => Err(error),
    }
}

async fn finish_queue_step(
    app: &AppHandle, state: &PasteQueue, source: Option<EntryIdentity>, pasted_at: Option<Instant>, missing: usize,
) -> AppResult<()> {
    let pasted = pasted_at.is_some();
    let delete = pasted && clipboard_ops::should_delete_after_paste(
        app.state::<SettingsState>().delete_after_paste.load(Ordering::Relaxed),
        missing > 0,
    );
    let history_before_notice = match source {
        Some(identity) => delete_queued_duplicate_before_notice(app, state, identity, delete).await,
        None => None,
    };
    let deleted = matches!(
        &history_before_notice,
        Some(Ok(Some(PasteHistoryChange::Deleted)))
    );
    let skip_hotkey = if pasted {
        None
    } else {
        registered_sequential_hotkey(app)
    };
    let ((progress, next), clipboard) = update(app, |queue| {
        let progress = queue.finish_step(pasted_at, source.filter(|_| deleted), skip_hotkey);
        let next = queue
            .items
            .front()
            .map(|item| (item.content_type.clone(), item.preview.clone()));
        Some((progress, next))
    })
    .expect("the step consumes one queue item");
    capsule::notify_sequential(app, progress, next, missing);

    let restoring = clipboard.is_some();
    if let Err(error) = restore(clipboard).await {
        crate::error!("Restoring the clipboard: {error}");
    }
    if pasted {
        if !restoring && history_before_notice.is_none() {
            tokio::time::sleep(Duration::from_millis(clipboard_ops::BATCH_STEP_DELAY_MS)).await;
        }
        let Some(source) = source else { return Ok(()) };
        let _ = app.emit("queue-item-pasted", source.id);
        let history_update = match history_before_notice {
            Some(result) => result.map(|_| ()),
            None => {
                clipboard_ops::handle_post_paste_actions(
                    app,
                    &app.state::<DbState>(),
                    Some(source),
                    delete,
                    Some(false),
                )
                .await
            }
        };
        if let Err(error) = history_update {
            crate::error!("Updating history after Sequential Paste: {error}");
        }
    }
    Ok(())
}

async fn delete_queued_duplicate_before_notice(
    app: &AppHandle, state: &PasteQueue, source: EntryIdentity, delete: bool,
) -> Option<AppResult<Option<PasteHistoryChange>>> {
    let resolve_duplicate_before_notice = delete
        && state
            .0
            .lock()
            .unwrap()
            .items
            .iter()
            .skip(1)
            .any(|item| item.source.identity() == Some(source));
    // A database/session deletion can also remove the next queued occurrence.
    // Keep the target's read delay before deleting, then report the resulting queue.
    if resolve_duplicate_before_notice {
        tokio::time::sleep(Duration::from_millis(clipboard_ops::BATCH_STEP_DELAY_MS)).await;
        Some(clipboard_ops::record_paste_history(
            app,
            &app.state::<DbState>(),
            source,
            true,
            Some(false),
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
