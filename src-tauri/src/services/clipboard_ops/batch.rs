use super::paste_format::{has_html_body, resolve_paste_format, target_rule, PasteFormat};
use super::{
    capture_clipboard_snapshot, check_payload_files, confirm_missing_files, current_entry_file,
    focus_for_paste, handle_post_paste_actions, inspect_payload_files, paste_target_is_frontmost,
    read_entry, resolve_paste_application, send_paste_keystroke,
    should_delete_after_paste, should_restore_clipboard, write_media_payload, write_plain_text,
    write_rich_text_payload, MissingFiles, MonitorPause, PasteApplication, PasteDestination,
    PasteMode, PasteTarget, PermissionPage, BATCH_RESTORE_DELAY_MS, BATCH_STEP_DELAY_MS, PASTE_LOCK,
    PASTE_TARGET_POLL_MS, PASTE_TARGET_WAIT_MS,
};
use crate::app_state::SessionHistory;
use crate::database::{is_text_type, DbState};
use crate::domain::models::EntryIdentity;
use crate::error::{AppError, AppResult};
use crate::infrastructure::macos_api::{clipboard, window};
use crate::infrastructure::repository::clipboard_repo::ClipboardRepository;
use crate::services::clipboard::normalize_plain_text_for_clipboard_paste;
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

#[derive(Debug, PartialEq)]
struct BatchStep {
    content_type: String,
    content: String,
    html: Option<String>,
}

impl BatchStep {
    fn text(content: String) -> Self {
        Self {
            content_type: "text".into(),
            content,
            html: None,
        }
    }

    fn can_join_text(&self) -> bool {
        let html_only = self.content_type == "rich_text"
            && self.content.is_empty()
            && has_html_body(self.html.as_deref());
        is_text_type(&self.content_type) && !html_only
    }

    fn write(
        &self,
        target: &PasteApplication,
        before_write: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<()> {
        if self.content_type == "text" {
            return write_plain_text(&self.content, before_write);
        }
        if self.content_type == "rich_text" {
            let html = self.html.as_deref()
                .ok_or_else(|| AppError::Validation("content_unavailable".into()))?;
            return write_rich_text_payload(&self.content, html, Some(target), before_write);
        }
        let paths = check_payload_files(&self.content, &self.content_type)?;
        write_media_payload(&self.content, &self.content_type, paths, before_write)
    }
}

fn build_batch_steps(
    items: impl IntoIterator<Item = AppResult<BatchStep>>,
    connector: &str,
    rule: Option<PasteFormat>,
) -> AppResult<Vec<BatchStep>> {
    let mut steps = Vec::new();
    let mut text = String::new();
    let mut items = items.into_iter().enumerate().peekable();
    let mut previous_was_text = false;
    while let Some((index, item)) = items.next() {
        let item = item?;
        if index > 0 {
            text.push_str(connector);
        }
        // 只给独自成段的富文本应用规则。只有图片的 HTML 和文件一样隔开两段文字。
        let can_join = item.can_join_text();
        let format = if item.content_type == "rich_text" {
            let single_rule = rule.filter(|_| {
                !previous_was_text && !matches!(items.peek(), Some((_, Ok(next))) if next.can_join_text())
            });
            resolve_paste_format(
                None, single_rule, &item.content_type, &item.content,
                item.html.as_deref(), PasteFormat::Plain,
            )
        } else {
            PasteFormat::Plain
        };
        if format == PasteFormat::Markdown {
            text.push_str(&crate::services::markdown::entry_to_markdown(
                &item.content,
                &item.content_type,
                item.html.as_deref(),
            ));
        } else if can_join && format == PasteFormat::Plain {
            text.push_str(&item.content);
        } else {
            // 原格式可能还带 RTF 或图片，连接符单独写入，保持各格式的内容一致。
            if !text.is_empty() {
                steps.push(BatchStep::text(std::mem::take(&mut text)));
            }
            steps.push(item);
        }
        previous_was_text = can_join;
    }
    if !text.is_empty() {
        steps.push(BatchStep::text(text));
    }
    Ok(steps)
}

fn read_batch_item(
    repo: &impl ClipboardRepository,
    session: &SessionHistory,
    source: &EntryIdentity,
) -> AppResult<BatchStep> {
    let (content, content_type, html, _) = crate::infrastructure::encryption::read_with_key(|| {
        read_entry(repo, session, source.id, Some(source.created_at))
    })
    .map_err(|_| AppError::Validation("content_unavailable".into()))?;
    Ok(BatchStep { content_type, content, html })
}

fn merged_text(
    repo: &impl ClipboardRepository,
    session: &SessionHistory,
    sources: &[EntryIdentity],
    connector: &str,
) -> AppResult<String> {
    let items = sources.iter().map(|source| {
        let item = read_batch_item(repo, session, source)?;
        if !item.can_join_text() {
            return Err(AppError::Validation("batch_copy_text_only".into()));
        }
        Ok(item)
    });
    let text = build_batch_steps(items, connector, None)?
        .pop()
        .ok_or_else(|| AppError::Validation("content_unavailable".into()))?;
    Ok(normalize_plain_text_for_clipboard_paste(&text.content))
}

#[tauri::command]
pub async fn copy_batch(
    app: AppHandle,
    sources: Vec<EntryIdentity>,
    connector: String,
) -> AppResult<()> {
    let _guard = PASTE_LOCK.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        let text = merged_text(
            &app.state::<DbState>().repo,
            &app.state::<SessionHistory>(),
            &sources,
            &connector,
        )?;
        clipboard::copy_merged_text(&text).map_err(AppError::Internal)
    })
    .await
    .map_err(|_| AppError::Internal("clipboard_write_failed".into()))?
}

fn resolve_batch_steps(
    repo: &impl ClipboardRepository,
    session: &SessionHistory,
    data_dir: Option<&Path>,
    sources: &[EntryIdentity],
    connector: &str,
    confirmed_missing: Option<&[String]>,
    rule: Option<PasteFormat>,
) -> AppResult<Vec<BatchStep>> {
    let mut missing = Vec::new();
    let items = sources.iter().map(|source| {
        let mut item = read_batch_item(repo, session, source)?;
        if let Some(path) =
            data_dir.and_then(|dir| current_entry_file(&item.content_type, &item.content, dir))
        {
            item.content = path;
        }
        if let Some(files) = inspect_payload_files(&item.content, &item.content_type, MissingFiles::Skip)? {
            if !files.missing.is_empty() {
                item.content = files.available.join("\n");
                missing.extend(files.missing);
            }
        }
        Ok(item)
    });
    let steps = build_batch_steps(items, connector, rule)?;
    confirm_missing_files(&missing, confirmed_missing)?;
    Ok(steps)
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchPasteResult {
    sent: usize,
    total: usize,
    stop_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_app: Option<String>,
}

impl BatchPasteResult {
    fn completed(&self) -> bool {
        self.stop_reason.is_none() && self.sent == self.total && self.total > 0
    }

    fn completed_sources<'a>(&self, sources: &'a [EntryIdentity]) -> &'a [EntryIdentity] {
        if self.completed() { sources } else { &[] }
    }
}

fn stop_reason(error: &AppError) -> &'static str {
    match error {
        AppError::Validation(code) if code == "paste_target_unavailable" => "paste_target_changed",
        AppError::Validation(code) if code == "clipboard_changed_during_paste" => {
            "clipboard_changed_during_paste"
        }
        AppError::Validation(code) if code == "accessibility_permission_required" => {
            "accessibility_permission_required"
        }
        AppError::Validation(code)
            if code == "file_missing" || code.starts_with("files_partially_missing ") =>
        {
            "file_missing"
        }
        AppError::Internal(code) if code == "paste_keystroke_failed" => "paste_keystroke_failed",
        _ => "clipboard_write_failed",
    }
}

async fn run_batch_steps(
    steps: &[BatchStep],
    handoff: impl std::future::Future<Output = AppResult<()>>,
    frontmost: impl Fn() -> bool,
    mut write: impl FnMut(&BatchStep) -> AppResult<isize>,
    wait_for_modifiers: impl AsyncFn() -> AppResult<()>,
    mut send: impl FnMut(isize) -> AppResult<()>,
) -> BatchPasteResult {
    let mut sent = 0;
    let total = steps.len();
    let result: AppResult<()> = async {
        handoff.await?;
        for step in steps {
            if !frontmost() {
                return Err(AppError::Validation("paste_target_unavailable".into()));
            }
            let change = write(step)?;
            wait_for_modifiers().await?;
            if !frontmost() {
                return Err(AppError::Validation("paste_target_unavailable".into()));
            }
            send(change)?;
            sent += 1;
            if sent < total {
                tokio::time::sleep(Duration::from_millis(BATCH_STEP_DELAY_MS)).await;
            }
        }
        Ok(())
    }
    .await;
    BatchPasteResult {
        sent,
        total,
        stop_reason: result.as_ref().err().map(stop_reason),
        blocked_app: None,
    }
}

async fn handoff(app: &AppHandle, generation: u64, pid: u32) -> AppResult<()> {
    focus_for_paste(app, generation, PasteTarget::ForegroundApp(pid)).await?;
    // 激活是异步的。只等待本程序交还焦点，不重复激活目标应用。
    for _ in 0..PASTE_TARGET_WAIT_MS / PASTE_TARGET_POLL_MS {
        if window::get_active_app_snapshot().pid != std::process::id() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(PASTE_TARGET_POLL_MS)).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn paste_batch(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    sources: Vec<EntryIdentity>,
    connector: String,
    delete_after_use: Option<bool>,
    move_to_top: Option<bool>,
    confirmed_missing: Option<Vec<String>>,
) -> AppResult<BatchPasteResult> {
    let generation = window::panel_generation();
    let destination = resolve_paste_application();
    let Some(target) = &destination.application else {
        return Ok(BatchPasteResult {
            sent: 0,
            total: 0,
            stop_reason: Some("paste_target_unavailable"),
            blocked_app: None,
        });
    };
    let _paste_guard = PASTE_LOCK.lock().await;
    destination.require_permission().map_err(|_| destination.permission_error(&app_handle, false))?;
    let delete = should_delete_after_paste(
        delete_after_use.unwrap_or(false),
        confirmed_missing.is_some(),
    );
    let handle = app_handle.clone();
    let bundle_id = target.bundle_id.clone();
    let (steps, sources) = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = crate::services::content_handler::app_data_dir(&handle);
        let state = handle.state::<DbState>();
        let steps = resolve_batch_steps(
            &state.repo,
            &handle.state::<SessionHistory>(),
            data_dir.as_deref(),
            &sources,
            &connector,
            confirmed_missing.as_deref(),
            target_rule(&state.repo.reader, bundle_id.as_deref()),
        )?;
        Ok::<_, AppError>((steps, sources))
    })
    .await
    .map_err(|_| AppError::Validation("content_unavailable".into()))??;
    if steps.is_empty() {
        return Ok(BatchPasteResult {
            sent: 0,
            total: 0,
            stop_reason: None,
            blocked_app: None,
        });
    }

    let initial_change = clipboard::change_count();
    let previous = capture_clipboard_snapshot()
        .ok_or_else(|| AppError::Validation("clipboard_snapshot_failed".into()))?;
    let pause = MonitorPause::start();
    let mut last_write = None;
    let frontmost = || paste_target_is_frontmost(target.pid);
    let mut result = run_batch_steps(
        &steps,
        handoff(&app_handle, generation, target.pid),
        frontmost,
        |step| {
            let expected = last_write.unwrap_or(initial_change);
            let written = step.write(target, || {
                // 图片读取和转码可能耗时，写入前再核对一次。
                destination.before_write()?;
                if !frontmost() {
                    return Err(AppError::Validation("paste_target_unavailable".into()));
                }
                if clipboard::change_count() != expected {
                    return Err(AppError::Validation(
                        "clipboard_changed_during_paste".into(),
                    ));
                }
                Ok(())
            });
            let change = clipboard::change_count();
            if change != expected && clipboard::is_own_change(change) {
                last_write = Some(change);
            }
            written?;
            Ok(change)
        },
        || PasteMode::Regular.wait_for_modifiers(),
        |change| send_paste_keystroke(&destination, change, PasteMode::Regular),
    )
    .await;

    if result.stop_reason == Some("accessibility_permission_required")
        && PermissionPage::current() == PermissionPage::ProtectionOverride
    {
        result.stop_reason = Some("paste_target_denied");
        result.blocked_app = Some(destination.name().to_owned());
        PasteDestination::notify_if_missing(&app_handle);
    }
    if last_write.is_some() {
        tokio::time::sleep(Duration::from_millis(BATCH_RESTORE_DELAY_MS)).await;
        let current = clipboard::change_count();
        if should_restore_clipboard(last_write, current, clipboard::is_own_change(current)) {
            if let Err(error) = clipboard::restore_pasteboard(&previous, current) {
                crate::error!("Restoring the clipboard after a batch paste: {error}");
                if result.completed() {
                    return Err(AppError::Internal("clipboard_restore_failed".into()));
                }
            }
        }
    }
    drop(pause);
    for &source in result.completed_sources(&sources) {
        handle_post_paste_actions(&app_handle, &state, Some(source), delete, move_to_top)
            .await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
