use rusqlite::{Connection, Result};

use base64::Engine;

pub use crate::infrastructure::encryption::{self, ENCRYPT_PREFIX};

pub use crate::domain::models::ClipboardEntry;
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use crate::infrastructure::repository::settings_repo::SqliteSettingsRepository;
use crate::infrastructure::repository::tag_repo::SqliteTagRepository;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// Acquired before session/database locks. Writers hold a read guard until
// their file reference is committed. Cleanup only runs with a write guard.
pub(crate) static ATTACHMENT_WRITERS: std::sync::RwLock<()> = std::sync::RwLock::new(());
static ATTACHMENT_WRITES_STOPPED: AtomicBool = AtomicBool::new(false);

pub(crate) fn stop_attachment_writes() {
    ATTACHMENT_WRITES_STOPPED.store(true, Ordering::Release);
}

pub struct DbState {
    /// Lock order: take SessionHistory or AppDataDir first, then this.
    /// Never wait for another lock while holding the connection (the repo
    /// methods lock it too).
    pub conn: Arc<Mutex<Connection>>,
    pub repo: SqliteClipboardRepository,
    pub settings_repo: SqliteSettingsRepository,
    pub tag_repo: SqliteTagRepository,
}

pub const TRANSLATE_PROVIDER: &str = "app.translate_provider";
pub const TRANSLATE_DEEPL_KEY: &str = "app.translate_deepl_key";
pub const TRANSLATE_OPENAI_BASE_URL: &str = "app.translate_openai_base_url";
pub const TRANSLATE_OPENAI_MODEL: &str = "app.translate_openai_model";
pub const TRANSLATE_OPENAI_KEY: &str = "app.translate_openai_key";

const SENSITIVE_KEYS: &[&str] = &[
    "mqtt_password",
    "mqtt_username",
    "ai_profiles",
    "cloud_sync_api_key",
    "cloud_sync_webdav_password",
    "e2e_key",
    TRANSLATE_DEEPL_KEY,
    TRANSLATE_OPENAI_KEY,
];

pub const SENSITIVE_TAGS: &[&str] = &["sensitive", "密码", "password"];

pub fn is_sensitive_key(key: &str) -> bool {
    SENSITIVE_KEYS.iter().any(|k| k.eq_ignore_ascii_case(key))
}

pub fn is_translation_secret(key: &str) -> bool {
    [TRANSLATE_DEEPL_KEY, TRANSLATE_OPENAI_KEY]
        .iter()
        .any(|setting| setting.eq_ignore_ascii_case(key))
}

pub fn is_translation_setting(key: &str) -> bool {
    is_translation_secret(key)
        || [TRANSLATE_PROVIDER, TRANSLATE_OPENAI_BASE_URL, TRANSLATE_OPENAI_MODEL]
            .iter()
            .any(|setting| setting.eq_ignore_ascii_case(key))
}

pub fn has_sensitive_tag(tags: &[String]) -> bool {
    tags.iter()
        .any(|t| SENSITIVE_TAGS.iter().any(|s| s.eq_ignore_ascii_case(t)))
}

pub fn is_text_type(content_type: &str) -> bool {
    matches!(content_type, "text" | "code" | "url" | "rich_text")
}

fn normalize_text(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn calc_text_hash(content: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let normalized = normalize_text(content);
    let mut hasher = crate::infrastructure::stable_hash::StableHasher::new();
    normalized.hash(&mut hasher);
    hasher.finish()
}

/// Hash of raw bytes that stays the same across Rust releases (stored hashes
/// and attachment names depend on it; see infrastructure::stable_hash).
pub fn stable_bytes_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = crate::infrastructure::stable_hash::StableHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// File extension from an image's magic bytes.
pub fn image_extension_from_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("jpg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.get(4..8) == Some(b"ftyp") && bytes.len() >= 16 {
        let end = u32::from_be_bytes(bytes[..4].try_into().ok()?) as usize;
        let brands = bytes.get(8..end.min(bytes.len()))?;
        brands.chunks_exact(4).enumerate().any(|(i, brand)| {
            i != 1 && matches!(brand, b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs")
        }).then_some("heic")
    } else {
        None
    }
}

/// Content-addressed attachment (`img_<hash>.<ext>` in `dir`). Written to a
/// temp file and renamed into place; an existing file of the wrong size (a
/// write cut short by a crash or a full disk) is rewritten instead of being
/// reused for good.
pub fn write_attachment(dir: &std::path::Path, bytes: &[u8], ext: &str) -> Option<std::path::PathBuf> {
    write_attachment_file(dir, bytes, ext, stable_bytes_hash(bytes), None)
}

static PENDING_ATTACHMENTS: std::sync::LazyLock<
    Mutex<std::collections::HashMap<std::path::PathBuf, usize>>,
> = std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub(crate) fn is_image_backup_dir(path: &std::path::Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("img_"))
        .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn managed_attachment(path: &std::path::Path, dir: &std::path::Path) -> bool {
    path.parent().is_some_and(|parent| parent == dir || (parent.parent() == Some(dir)
        && is_image_backup_dir(parent) && parent.symlink_metadata().is_ok_and(|meta| meta.is_dir())))
}

/// Keep Finder's basename while isolating files with different contents.
pub(crate) fn copy_named_image(source: &std::path::Path, dir: &std::path::Path,
    pending: Option<&mut PendingAttachments>) -> Option<(std::path::PathBuf, i64)> {
    if ATTACHMENT_WRITES_STOPPED.load(Ordering::Acquire) {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    let mut copy = tempfile::NamedTempFile::new_in(dir).ok()?;
    let len = std::io::copy(&mut std::fs::File::open(source).ok()?, &mut copy).ok()?;
    let hash = hash_image_file(copy.path())?;
    let folder = dir.join(format!("img_{:016x}", hash as u64));
    std::fs::create_dir_all(&folder).ok()?;
    if !folder.symlink_metadata().ok()?.is_dir() { return None; }
    let path = folder.join(source.file_name()?);
    if let Some(pending) = pending { pending.protect(&path); }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == len) {
        copy.persist(&path).ok()?;
    }
    Some((path, hash))
}

#[derive(Default)]
pub(crate) struct PendingAttachments(Vec<std::path::PathBuf>);

impl PendingAttachments {
    pub fn paths(&self) -> &[std::path::PathBuf] {
        &self.0
    }

    pub fn protect(&mut self, path: &std::path::Path) {
        *PENDING_ATTACHMENTS
            .lock()
            .unwrap()
            .entry(path.to_path_buf())
            .or_default() += 1;
        self.0.push(path.to_path_buf());
    }

    pub fn write(
        &mut self,
        dir: &std::path::Path,
        bytes: &[u8],
        ext: &str,
        hash: u64,
    ) -> Option<std::path::PathBuf> {
        write_attachment_file(dir, bytes, ext, hash, Some(self))
    }
}

impl Drop for PendingAttachments {
    fn drop(&mut self) {
        let mut pending = PENDING_ATTACHMENTS.lock().unwrap();
        for path in &self.0 {
            let count = pending.get_mut(path).expect("registered attachment");
            *count -= 1;
            if *count == 0 {
                pending.remove(path);
            }
        }
    }
}

/// A capture is still writing or committing this file: never delete it yet.
pub(crate) fn is_attachment_pending(path: &std::path::Path) -> bool {
    PENDING_ATTACHMENTS.lock().unwrap().contains_key(path)
}

pub(crate) fn media_writes_pending(root: &std::path::Path) -> bool {
    PENDING_ATTACHMENTS.lock().unwrap().keys().any(|path| path.starts_with(root))
}

fn write_attachment_file(
    dir: &std::path::Path,
    bytes: &[u8],
    ext: &str,
    hash: u64,
    pending: Option<&mut PendingAttachments>,
) -> Option<std::path::PathBuf> {
    if ATTACHMENT_WRITES_STOPPED.load(Ordering::Acquire) {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    let name = format!("img_{hash:x}.{ext}");
    let path = dir.join(&name);
    if let Some(pending) = pending {
        pending.protect(&path);
    }
    let intact = std::fs::metadata(&path)
        .map(|meta| meta.len() == bytes.len() as u64)
        .unwrap_or(false);
    if !intact {
        let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
        if std::fs::write(&temp, bytes)
            .and_then(|()| std::fs::rename(&temp, &path))
            .is_err()
        {
            let _ = std::fs::remove_file(&temp);
            return None;
        }
    }
    Some(path)
}

pub fn calc_image_hash_from_bytes(bytes: &[u8]) -> Option<i64> {
    Some(stable_bytes_hash(bytes) as i64)
}

pub fn calc_image_hash(base64_data: &str) -> Option<i64> {
    let trimmed = base64_data.trim();
    if !trimmed.starts_with("data:") && (trimmed.starts_with('/') || trimmed.contains(":\\")) {
        return hash_image_file(std::path::Path::new(trimmed));
    }
    let parts: Vec<&str> = trimmed.splitn(2, ',').collect();
    let payload = if parts.len() == 2 { parts[1] } else { trimmed };
    let payload_clean = payload.replace("\r", "").replace("\n", "");
    if payload_clean.trim().is_empty() {
        return None;
    }

    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload_clean.trim())
        .ok()?;

    calc_image_hash_from_bytes(&bytes)
}

fn hash_image_file(path: &std::path::Path) -> Option<i64> {
    use std::hash::Hasher;
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let size = usize::try_from(metadata.len()).ok()?;
    let mut hasher = crate::infrastructure::stable_hash::StableHasher::new();
    hasher.write_usize(size); // Same length prefix as hashing a byte slice.
    let mut buf = [0; 64 * 1024];
    let mut read = 0;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        read += n;
        hasher.write(&buf[..n]);
    }
    (read == size).then(|| hasher.finish() as i64)
}

pub(crate) const DB_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) fn open_read_only(path: &std::path::Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(DB_BUSY_TIMEOUT)?;
    conn.execute_batch("PRAGMA query_only=ON")?;
    Ok(conn)
}

pub fn init_db(path: &str) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(DB_BUSY_TIMEOUT)?;

    // Performance and space pragmas
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA auto_vacuum = FULL;
        PRAGMA mmap_size = 0;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -8192;
    ",
    )?;

    // Run migrations
    crate::infrastructure::repository::migrations::run_migrations(&conn)?;

    // Initialize default settings
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM settings WHERE key = ?1",
        [LEGACY_AUTOSTART_PENDING_KEY],
    )?;
    seed_defaults(&tx)?;
    tx.commit()?;

    Ok(conn)
}

// save_entry removed (migrated to repository)

pub(crate) fn attachment_extension(image_bytes: &[u8], extension: &str) -> &'static str {
    // The bytes decide the extension: a GIF from a data URL labelled PNG, or a
    // BMP, used to be saved as .png.
    image_extension_from_magic(image_bytes).unwrap_or(
        match extension.trim().to_ascii_lowercase().as_str() {
            "gif" => "gif",
            "jpg" | "jpeg" => "jpg",
            "webp" => "webp",
            "bmp" => "bmp",
            "heic" | "heif" => "heic",
            _ => "png",
        },
    )
}

pub fn save_image_bytes_to_file_with_extension(
    image_bytes: &[u8],
    data_dir: &std::path::Path,
    extension: &str,
) -> Option<String> {
    let extension = attachment_extension(image_bytes, extension);
    write_attachment(&data_dir.join("attachments"), image_bytes, extension)
        .map(|path| path.to_string_lossy().to_string())
}

pub fn save_image_bytes_to_file(png_bytes: &[u8], data_dir: &std::path::Path) -> Option<String> {
    save_image_bytes_to_file_with_extension(png_bytes, data_dir, "png")
}

pub fn save_image_to_file(data_url: &str, data_dir: &std::path::Path) -> Option<String> {
    let parts: Vec<&str> = data_url.splitn(2, ',').collect();
    if parts.len() < 2 {
        return None;
    }

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(parts[1])
        .ok()?;

    save_image_bytes_to_file(&decoded, data_dir)
}

/// Where a stored file path of an entry points now. Stored paths are
/// absolute, so attachments outlive a move of the data folder (an older app
/// folder renamed on upgrade, a restored backup) only under their name in
/// this data folder's attachments. `None` when the file is in neither place.
pub fn resolve_entry_file_path(
    raw_path: &str,
    data_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let raw_path = raw_path.trim();
    if raw_path.is_empty() {
        return None;
    }
    let path = std::path::Path::new(raw_path);
    if path.exists() {
        return Some(path.to_path_buf());
    }
    resolve_current_attachment(path, data_dir)
}

pub(crate) fn resolve_current_attachment(
    path: &std::path::Path,
    data_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    // Only an attachment of an older data folder moves with it. A missing
    // file of the user's own must not resolve to an unrelated attachment
    // that happens to share its name.
    let parent = path.parent()?;
    let attachments = std::ffi::OsStr::new("attachments");
    let mut folder = data_dir.join(attachments);
    if is_image_backup_dir(parent) && parent.parent()?.file_name() == Some(attachments) {
        folder.push(parent.file_name()?);
    } else if parent.file_name() != Some(attachments) { return None; }
    let candidate = folder.join(path.file_name()?);
    candidate.is_file().then_some(candidate)
}

// get_history removed (migrated to repository)

// search_history removed (migrated to repository)

// get_important_items removed (migrated to repository)

// delete_entry_db, delete_entry, enforce_storage_limit, clear_history removed (migrated to repository)

/// Queues the one-time launch-at-login default for a fresh database.
pub const AUTOSTART_FIRST_RUN_KEY: &str = "app.autostart_first_run_pending";
pub(crate) const LEGACY_AUTOSTART_PENDING_KEY: &str = "app.autostart_pending";
/// Retains the user's choice while login item cleanup is pending.
pub const AUTOSTART_OFF_PENDING_KEY: &str = "app.autostart_off_pending";

pub const DEFAULT_WAKE_HOTKEY: &str = "Ctrl+Z";
pub(crate) const WAKE_HOTKEY_MIGRATED: &str = "app.wake_hotkey_migrated";
pub(crate) const RECORDING_PAUSE_KEY: &str = "app.recording_pause";
pub(crate) const PASTE_FORMAT_RULES_KEY: &str = "app.paste_format_rules";

pub fn is_managed_setting(key: &str) -> bool {
    matches!(
        key,
        AUTOSTART_FIRST_RUN_KEY | AUTOSTART_OFF_PENDING_KEY | LEGACY_AUTOSTART_PENDING_KEY
            | WAKE_HOTKEY_MIGRATED | RECORDING_PAUSE_KEY
    )
}

/// Defaults for every DewClip setting. `INSERT OR IGNORE`: saved values win.
pub const DEFAULT_SETTINGS: &[(&str, &str)] = &[
    ("app.hotkey", DEFAULT_WAKE_HOTKEY),
    ("app.silent_start", "false"),
    ("app.window_position_mode", "follow_mouse"),
    ("app.hide_tray_icon", "false"),
    ("app.hide_dock_icon", "false"),
    ("app.glass_level", "35"),
    (crate::app::appearance::SETTING_KEY, "system"),
    ("app.persistent", "true"),
    ("app.history_retention_days", "0"),
    ("app.storage_limit_mb", "0"),
    ("app.download_remote_images", "true"),
    (crate::services::updater::ENABLED_KEY, "true"),
    ("app.remote_image_max_mb", "8"),
    ("app.delete_after_paste", "false"),
    ("app.move_to_top_after_paste", "true"),
    ("app.sequential_hotkey", "Alt+V"),
    ("app.cleanup_rules", ""),
    ("app.app_cleanup_policies", "[]"),
    ("app.window_pinned", "false"),
];

pub(crate) const BYTES_PER_MB: u64 = 1024 * 1024;

pub(crate) fn remote_image_max_bytes(value: &str) -> u64 {
    value.parse::<u64>().ok().filter(|mb| (1..=32).contains(mb)).unwrap_or(8) * BYTES_PER_MB
}

pub fn seed_defaults(conn: &Connection) -> Result<()> {
    for (key, value) in DEFAULT_SETTINGS {
        conn.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
            [*key, *value],
        )?;
    }
    let first_migration = conn.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, 'true')",
        [WAKE_HOTKEY_MIGRATED],
    )? != 0;
    if first_migration {
        use crate::app::commands::hotkey_cmd::parse_shortcut;
        let sequential = SqliteSettingsRepository::get_raw(conn, "app.sequential_hotkey")?;
        if sequential.as_deref().and_then(parse_shortcut) != parse_shortcut(DEFAULT_WAKE_HOTKEY) {
            conn.execute(
                "UPDATE settings SET value = ?1 WHERE key = 'app.hotkey' AND value = 'Alt+Z'",
                [DEFAULT_WAKE_HOTKEY],
            )?;
        }
    }
    Ok(())
}

// Migrated to repositories: toggle_pin, update_pinned_order, get_entry_by_content,
// update_entry_content, insert_entry, get_entry_content, get_entry_content_full,
// get_entry_content_with_html, get_entry_by_id, update_entry_tags, get_all_tags,
// create_tag, rename_tag, delete_tag_globally, get_entries_by_tag, set_tag_color, get_tag_colors

#[cfg(test)]
mod tests;
