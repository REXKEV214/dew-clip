use crate::app::commands::thumbnail_cmd::{thumbnail_dir, SessionPreviews, THUMBNAIL_WRITERS};
use crate::app::data_directory::session_storage_root;
use crate::app_state::{AppDataDir, SessionHistory, SettingsState};
use crate::database::{DbState, ATTACHMENT_WRITERS, BYTES_PER_MB};
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use crate::infrastructure::repository::clipboard_repo::deletion::{expire_deletions, next_expiry};
use crate::infrastructure::repository::settings_repo::SettingsRepository;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

const STARTUP_DELAY: Duration = Duration::from_secs(5);
const SESSION_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(10 * 60);
const CAPTURE_DELAY: Duration = Duration::from_secs(2);
const DAY_MS: u64 = 86_400_000;
static CLEANUP_LOCK: Mutex<()> = Mutex::new(());
static SWEEPER_SIGNAL: OnceLock<SyncSender<()>> = OnceLock::new();
static MAINTENANCE_REQUESTED: AtomicBool = AtomicBool::new(false);
static PREVIEW_SWEEP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    database_bytes: u64,
    history_attachments_bytes: u64,
    favorites_media_bytes: u64,
    thumbnail_cache_bytes: u64,
    total_bytes: u64,
    protected_over_limit: bool,
}

fn path_bytes(path: &Path) -> io::Result<u64> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        return Ok(0);
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut bytes = 0;
    for entry in entries {
        bytes += path_bytes(&entry?.path())?;
    }
    Ok(bytes)
}

fn database_bytes(root: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for file in ["clipboard.db", "clipboard.db-wal", "clipboard.db-shm"] {
        bytes += path_bytes(&root.join(file))?;
    }
    Ok(bytes)
}

fn storage_usage(root: &Path, thumbnail_cache: &Path) -> io::Result<StorageUsage> {
    let database_bytes = database_bytes(root)?;
    let history_attachments_bytes = path_bytes(&root.join("attachments"))?;
    let favorites_media_bytes = path_bytes(&root.join("favorites"))?;
    let thumbnail_cache_bytes =
        path_bytes(thumbnail_cache)? + path_bytes(&session_storage_root(root).join("thumbnails"))?;
    Ok(StorageUsage {
        database_bytes,
        history_attachments_bytes,
        favorites_media_bytes,
        thumbnail_cache_bytes,
        total_bytes: database_bytes
            + history_attachments_bytes
            + favorites_media_bytes
            + thumbnail_cache_bytes,
        protected_over_limit: false,
    })
}

fn clear_thumbnail_dirs(root: &Path, thumbnail_cache: &Path) -> io::Result<u64> {
    let _thumbnails = THUMBNAIL_WRITERS.write().unwrap();
    let session_cache = session_storage_root(root).join("thumbnails");
    let mut released = 0;
    for dir in [thumbnail_cache, session_cache.as_path()] {
        match dir.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => {
                released += path_bytes(dir)?;
                fs::remove_dir_all(dir)?;
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        };
    }
    Ok(released)
}

#[tauri::command(async)]
pub fn get_storage_usage(app: AppHandle) -> AppResult<StorageUsage> {
    let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
    let mut usage = storage_usage(&root, &thumbnail_dir(&app)?)?;
    let limit = app
        .state::<SettingsState>()
        .storage_limit_mb
        .load(Ordering::Relaxed);
    if limit > 0 {
        let db = app.state::<DbState>();
        let conn = db.conn.lock().unwrap();
        let max_bytes = limit.saturating_mul(BYTES_PER_MB);
        usage.protected_over_limit = protected_over_limit(&db.repo, &conn, &root, max_bytes)?;
    }
    Ok(usage)
}

#[tauri::command(async)]
pub fn clear_thumbnail_cache(app: AppHandle) -> AppResult<u64> {
    let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
    let cache = thumbnail_dir(&app)?;
    Ok(app.state::<SessionPreviews>().while_clearing(|| clear_thumbnail_dirs(&root, &cache))?)
}

#[tauri::command(async)]
pub fn run_storage_cleanup_now(
    app: AppHandle,
    change: Option<StorageSettingChange>,
) -> AppResult<usize> {
    let _cleanup = CLEANUP_LOCK.lock().unwrap();
    // Saving under this lock lets the confirmed cleanup report its own deletions.
    if let Some(change) = change {
        let settings = app.state::<SettingsState>();
        let field = match change.key.as_str() {
            "app.history_retention_days" => &settings.history_retention_days,
            "app.storage_limit_mb" => &settings.storage_limit_mb,
            _ => return Err(AppError::Validation("unknown storage setting".into())),
        };
        let value: u64 = change
            .value
            .parse()
            .map_err(|error| AppError::Validation(format!("{error}")))?;
        app.state::<DbState>()
            .settings_repo
            .set(&change.key, &change.value)?;
        field.store(value, Ordering::Relaxed);
    }
    run_maintenance(&app, true).map(|(count, _)| count)
}

#[derive(Deserialize)]
pub struct StorageSettingChange {
    key: String,
    value: String,
}

#[derive(Clone, Copy)]
enum CleanupRule {
    Age(i64),
    Size(u64),
}

fn checkpoint(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        Ok(row.get::<_, i64>(0)? == 0)
    })
}

fn database_used_bytes(conn: &Connection) -> rusqlite::Result<u64> {
    conn.query_row(
        "SELECT (page_count - freelist_count) * page_size
         FROM pragma_page_count(), pragma_freelist_count(), pragma_page_size()",
        [],
        |row| row.get(0),
    )
}

fn history_used_bytes(repo: &SqliteClipboardRepository, conn: &Connection, root: &Path) -> AppResult<u64> {
    Ok(database_used_bytes(conn)?.saturating_add(repo.referenced_attachment_bytes(conn, root)?))
}

fn protected_over_limit(
    repo: &SqliteClipboardRepository,
    conn: &Connection,
    root: &Path,
    max_bytes: u64,
) -> AppResult<bool> {
    Ok(database_used_bytes(conn)?.saturating_add(path_bytes(&root.join("attachments"))?) > max_bytes
        && repo.protected_history_bytes(conn, &root.join("attachments"), max_bytes)? > max_bytes)
}

fn apply_batch<'a>(
    rule: CleanupRule,
    repo: &SqliteClipboardRepository,
    conn: &Connection,
    root: &Path,
    session: impl Iterator<Item = &'a ClipboardEntry> + Clone,
    deleted: &mut HashSet<EntryIdentity>,
) -> AppResult<bool> {
    let (cutoff, limit, before) = match rule {
        CleanupRule::Age(cutoff) => (Some(cutoff), 500, None),
        CleanupRule::Size(max_bytes) => {
            // 到期记录分批释放空间，剩余行仍然占用的页不能算在有效历史上。
            if conn.query_row("SELECT EXISTS(SELECT 1 FROM deleted_history)", [], |row| row.get::<_, bool>(0))? {
                return Ok(false);
            }
            let attachments = path_bytes(&root.join("attachments"))?;
            // Files on disk are an upper bound. The deletion decision uses live pages.
            if database_bytes(root)?.saturating_add(attachments) <= max_bytes {
                return Ok(false);
            }
            // Reclaim pending files and transient WAL growth before deleting history.
            repo.sweep_attachment_deletions(conn, root, Vec::new(), session.clone())?;
            if !checkpoint(conn)? {
                return Err(AppError::Database("WAL checkpoint busy".into()));
            }
            let before = history_used_bytes(repo, conn, root)?;
            if before <= max_bytes
                || repo.protected_history_bytes(conn, &root.join("attachments"), max_bytes)?
                    > max_bytes
            {
                return Ok(false);
            }
            (None, 50, Some(before))
        }
    };
    let batch = repo.prune_history_batch(conn, root, cutoff, limit)?;
    if batch.is_empty() {
        return Ok(false);
    }
    let full_batch = batch.len() == limit as usize;
    deleted.extend(batch);
    let sweep = repo.sweep_attachment_deletions(conn, root, Vec::new(), session);
    let checkpointed = checkpoint(conn)?;
    sweep?;
    if let (CleanupRule::Size(max_bytes), Some(before)) = (rule, before) {
        if !checkpointed {
            return Err(AppError::Database("WAL checkpoint busy".into()));
        }
        let after = history_used_bytes(repo, conn, root)?;
        return Ok(after > max_bytes && after < before);
    }
    Ok(full_batch)
}

fn run_maintenance(app: &AppHandle, wait: bool) -> AppResult<(usize, bool)> {
    let settings = app.state::<SettingsState>();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let days = settings.history_retention_days.load(Ordering::Relaxed);
    let mb = settings.storage_limit_mb.load(Ordering::Relaxed);
    let age = (days > 0).then(|| {
        CleanupRule::Age(
            now.saturating_sub(days.saturating_mul(DAY_MS).min(i64::MAX as u64) as i64),
        )
    });
    let size = (mb > 0).then(|| CleanupRule::Size(mb.saturating_mul(BYTES_PER_MB)));
    let mut deleted = HashSet::new();
    let run = (|| -> AppResult<bool> {
        for rule in [age, size].into_iter().flatten() {
            loop {
                // Limit contention with capture by releasing every lock between batches.
                let _attachments = if wait {
                    ATTACHMENT_WRITERS.write().unwrap()
                } else {
                    match ATTACHMENT_WRITERS.try_write() {
                        Ok(lock) => lock,
                        Err(TryLockError::WouldBlock) => return Ok(false),
                        Err(error) => panic!("{error}"),
                    }
                };
                let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
                let session = app.state::<SessionHistory>();
                let session = session.0.read().unwrap();
                let db = app.state::<DbState>();
                let conn = db.conn.lock().unwrap();
                // A settings reset or a looser limit can arrive between batches.
                if settings.history_retention_days.load(Ordering::Relaxed) != days
                    || settings.storage_limit_mb.load(Ordering::Relaxed) != mb
                {
                    return Ok(false);
                }
                if !apply_batch(rule, &db.repo, &conn, &root, session.iter(), &mut deleted)? {
                    break;
                }
            }
        }
        Ok(true)
    })();
    if !deleted.is_empty() {
        // The queue's own removal keeps its counts, hotkey and events in step.
        let queue_app = app.clone();
        let removed = deleted.clone();
        tauri::async_runtime::spawn(async move {
            let _guard = crate::services::clipboard_ops::PASTE_LOCK.lock().await;
            crate::services::paste_queue::remove_deleted_items(&queue_app, |identity| removed.contains(&identity)).await;
        });
        let _ = app.emit("clipboard-changed", ());
    }
    run.map(|completed| (deleted.len(), completed))
}

pub(crate) fn after_capture(app: &AppHandle, entry: &ClipboardEntry) {
    static CAPTURES: AtomicUsize = AtomicUsize::new(0);
    let captures = CAPTURES.fetch_add(1, Ordering::Relaxed);
    if captures % 20 == 19 || matches!(entry.content_type.as_str(), "image" | "rich_text") {
        request_maintenance(app);
    }
}

pub(crate) fn after_attachments(app: &AppHandle) {
    if app
        .state::<SettingsState>()
        .persistent
        .load(Ordering::Relaxed)
    {
        request_maintenance(app);
    }
}

fn request_maintenance(app: &AppHandle) {
    let settings = app.state::<SettingsState>();
    if settings.history_retention_days.load(Ordering::Relaxed) == 0
        && settings.storage_limit_mb.load(Ordering::Relaxed) == 0
    {
        return;
    }
    MAINTENANCE_REQUESTED.store(true, Ordering::Release);
    wake_sweeper();
}

pub(crate) fn request_preview_sweep() {
    PREVIEW_SWEEP_REQUESTED.store(true, Ordering::Release);
    wake_sweeper();
}

pub(crate) fn wake_sweeper() {
    if let Some(sender) = SWEEPER_SIGNAL.get() {
        let _ = sender.try_send(());
    }
}

pub(crate) fn after_history_deletion(app: &AppHandle) {
    if app.state::<SettingsState>().storage_limit_mb.load(Ordering::Relaxed) != 0 {
        request_maintenance(app);
    }
}

fn clean_expired_history(app: &AppHandle) -> AppResult<(bool, Option<Instant>)> {
    let root = app.state::<AppDataDir>().0.lock().unwrap().clone();
    let db = app.state::<DbState>();
    let mut cleaned = false;
    loop {
        let conn = db.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let Some(deadline) = next_expiry(&conn, now)? else {
            return Ok((cleaned, None));
        };
        if deadline > now {
            // 只在有撤销期限时定期复查系统时间，处理休眠和时钟回拨。
            let delay = Duration::from_millis((deadline - now).min(1000) as u64);
            return Ok((cleaned, Some(Instant::now() + delay)));
        }
        cleaned |= expire_deletions(&conn, &root, now)? > 0;
    }
}

pub(crate) fn start_sweeper(app: AppHandle) {
    let (sender, receiver) = mpsc::sync_channel(1);
    SWEEPER_SIGNAL
        .set(sender)
        .expect("storage sweeper already started");
    std::thread::spawn(move || {
        let mut session_sweep = Instant::now();
        let startup = session_sweep + STARTUP_DELAY;
        let mut reconciliation = session_sweep;
        let mut maintenance = startup;
        let mut after_capture: Option<Instant> = None;
        loop {
            let expiry = match clean_expired_history(&app) {
                Ok((cleaned, expiry)) => {
                    if cleaned {
                        session_sweep = Instant::now();
                        after_history_deletion(&app);
                    }
                    expiry
                }
                Err(error) => {
                    crate::error!(">>> [STORAGE] {error}");
                    Some(Instant::now() + CAPTURE_DELAY)
                }
            };
            let now = Instant::now();
            if now >= session_sweep {
                let due = now >= reconciliation;
                if crate::services::clipboard::sweep_files(&app, due) && due {
                    reconciliation = now + Duration::from_millis(DAY_MS);
                }
                session_sweep = now + SESSION_SWEEP_INTERVAL;
            }
            if now >= maintenance || after_capture.is_some_and(|due| now >= due) {
                if now >= maintenance {
                    maintenance = now + MAINTENANCE_INTERVAL;
                }
                after_capture = None;
                let outcome = match CLEANUP_LOCK.try_lock() {
                    Ok(_cleanup) => run_maintenance(&app, false),
                    Err(TryLockError::WouldBlock) => Ok((0, false)),
                    Err(error) => panic!("{error}"),
                };
                match outcome {
                    Ok((_, false)) => after_capture = Some(Instant::now() + CAPTURE_DELAY),
                    Err(error) => crate::error!(">>> [STORAGE] {error}"),
                    _ => {}
                }
            }
            let next = session_sweep
                .min(expiry.unwrap_or(maintenance))
                .min(maintenance)
                .min(after_capture.unwrap_or(maintenance));
            match receiver.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(()) => {
                    if PREVIEW_SWEEP_REQUESTED.swap(false, Ordering::AcqRel) {
                        crate::app::commands::thumbnail_cmd::sweep_session_previews(&app, false);
                    }
                    if MAINTENANCE_REQUESTED.swap(false, Ordering::AcqRel) {
                        after_capture.get_or_insert(
                            (Instant::now() + CAPTURE_DELAY).max(startup).min(maintenance),
                        );
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests;
