use crate::database::{
    calc_image_hash, calc_text_hash,
    has_sensitive_tag, is_text_type, save_image_bytes_to_file_with_extension, save_image_to_file,
};
use crate::domain::models::{ClipboardEntry, EntryIdentity};
use crate::infrastructure::encryption;
use crate::services::clipboard::file_names_match;
use rusqlite::{params, OptionalExtension};
use rusqlite::Connection;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use urlencoding::decode;

mod search;

struct StoredCapture {
    content: String,
    preview: String,
    html_content: Option<String>,
    content_hash: i64,
    is_external: bool,
    tags: Vec<String>,
}

const RICH_IMAGE_FALLBACK_PREFIX: &str = "<!--DEWCLIP_RICH_IMAGE:";
const RICH_IMAGE_FALLBACK_SUFFIX: &str = "-->";
const PASTED_ATTACHMENT_GRACE_MS: i64 = 120_000;
const DELETABLE_HISTORY: &str = "history.is_pinned = 0
    AND (history.tags = '[]' OR history.tags IS NULL)
    AND NOT EXISTS (SELECT 1 FROM entry_tags WHERE entry_id = history.id)";

fn decode_for_cleanup(value: &str) -> Result<std::borrow::Cow<'_, str>, String> {
    if encryption::is_encrypted_value(value) {
        return encryption::decrypt_stored_value(value).map(std::borrow::Cow::Owned);
    }
    Ok(std::borrow::Cow::Borrowed(value))
}

pub struct AttachmentNames(Vec<(usize, regex::RegexSet)>);

impl AttachmentNames {
    pub fn new(paths: &[PathBuf]) -> Result<Self, String> {
        const CHUNK_SIZE: usize = 64;
        let mut sets = Vec::new();
        for (index, chunk) in paths.chunks(CHUNK_SIZE).enumerate() {
            let mut patterns = Vec::with_capacity(chunk.len());
            for path in chunk {
                let parent = path.parent().ok_or("invalid_attachment_name")?;
                let name = if crate::database::is_image_backup_dir(parent) {
                    parent.parent().and_then(|dir| path.strip_prefix(dir).ok()).and_then(|name| name.to_str())
                } else {
                    path.file_name().and_then(|name| name.to_str())
                }.ok_or("invalid_attachment_name")?;
                let mut alternatives = vec![regex::escape(name)];
                let encoded = urlencoding::encode(name);
                if encoded != name {
                    alternatives.push(regex::escape(&encoded));
                }
                if name.contains('&') {
                    alternatives.push(regex::escape(&name.replace('&', "&amp;")));
                }
                patterns.push(alternatives.join("|"));
            }
            let regex = regex::RegexSet::new(patterns).map_err(|e| e.to_string())?;
            sets.push((index * CHUNK_SIZE, regex));
        }
        Ok(Self(sets))
    }

    pub fn references(&self, value: &str, found: &mut HashSet<usize>) {
        let decoded = value.contains('%').then(|| decode(value).ok()).flatten();
        for (offset, regex) in &self.0 {
            found.extend(regex.matches(value).into_iter().map(|i| offset + i));
            if let Some(std::borrow::Cow::Owned(text)) = &decoded {
                found.extend(regex.matches(text).into_iter().map(|i| offset + i));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ClipboardSortMode {
    #[default]
    Activity,
    Created,
    LastUsed,
    Usage,
    Manual,
    /// Newest copy first, pinned or not. Not a list setting: the plain text
    /// paste hotkey uses it so a pin at the top of the list never wins.
    Recent,
}

impl ClipboardSortMode {
    pub fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("created") => Self::Created,
            Some("last_used") => Self::LastUsed,
            Some("usage") => Self::Usage,
            Some("manual") => Self::Manual,
            Some(_) => Self::Activity,
            None => Self::Manual,
        }
    }

    fn sort_expression(self) -> &'static str {
        match self {
            Self::Activity | Self::Manual => "CASE WHEN is_pinned = 1 THEN pinned_order ELSE 0 END",
            Self::Created => "CASE WHEN is_pinned = 1 THEN pinned_order WHEN created_at > 0 THEN created_at ELSE sort_at END",
            Self::LastUsed => "CASE WHEN is_pinned = 1 THEN pinned_order ELSE last_used_at END",
            Self::Usage => "CASE WHEN is_pinned = 1 THEN pinned_order ELSE use_count END",
            Self::Recent => "0",
        }
    }

    fn order_clause(self) -> String {
        if self == Self::Recent {
            "sort_at DESC, id DESC".to_owned()
        } else {
            format!("is_pinned DESC, {} DESC, sort_at DESC, id DESC", self.sort_expression())
        }
    }

    fn key(self, entry: &ClipboardEntry) -> (bool, i64, i64, i64) {
        let pinned = self != Self::Recent && entry.is_pinned;
        let primary = if pinned {
            entry.pinned_order
        } else {
            match self {
                Self::Created if entry.created_at > 0 => entry.created_at,
                Self::Created => entry.timestamp,
                Self::LastUsed => entry.last_used_at,
                Self::Usage => i64::from(entry.use_count),
                _ => 0,
            }
        };
        (pinned, primary, entry.sort_at, entry.id)
    }

    pub fn compare(self, a: &ClipboardEntry, b: &ClipboardEntry) -> std::cmp::Ordering {
        self.key(b).cmp(&self.key(a))
    }
}

/// An entry as the user saw it when confirming a deletion.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmedEntry {
    pub id: i64,
    pub created_at: i64,
    pub is_pinned: bool,
}

impl ConfirmedEntry {
    pub(crate) fn identity(&self) -> EntryIdentity {
        EntryIdentity { id: self.id, created_at: self.created_at }
    }
}

/// Error code: the confirmed entries are no longer what is stored.
pub const SELECTION_CHANGED: &str = "selection_changed";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasteHistoryChange {
    Deleted,
    Used,
    MovedToTop,
}

pub fn matches_type(entry: &ClipboardEntry, filter: Option<&str>) -> bool {
    filter.is_none_or(|kind| entry.content_type == kind || (kind == "text" && entry.content_type == "rich_text"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn type_filter_sql(kind: Option<&str>) -> &'static str {
    match kind {
        None => ":kind IS NULL",
        Some("rich_text") => "content_type = :kind",
        Some(_) => "(CASE WHEN content_type = 'rich_text' THEN 'text' ELSE content_type END) = :kind",
    }
}

const HISTORY_READABLE: &str =
    "(CASE WHEN content GLOB 'enc1:*' OR content GLOB 'dpapi:*' THEN dewclip_decodable(content) ELSE 1 END)
     AND (CASE WHEN preview GLOB 'enc1:*' OR preview GLOB 'dpapi:*' THEN dewclip_decodable(preview) ELSE 1 END)";

const DECODED_CONTENT: &str =
    "CASE WHEN content GLOB 'enc1:*' OR content GLOB 'plain:*' OR content GLOB 'dpapi:*'
          THEN dewclip_decode(content) ELSE content END";
const DECODED_PREVIEW: &str =
    "CASE WHEN preview GLOB 'enc1:*' OR preview GLOB 'plain:*' OR preview GLOB 'dpapi:*'
          THEN dewclip_decode(preview) ELSE preview END";

fn history_columns(id_column: &str) -> String {
    format!(
        "{id_column} AS id, content_type,
         CASE WHEN octet_length(content) > 2000 AND content_type IN ('text','code','url','rich_text')
                   AND instr(content, char(0)) = 0
              THEN substr({DECODED_CONTENT}, 1, 2001) ELSE {DECODED_CONTENT} END,
         source_app, sort_at, {DECODED_PREVIEW}, is_pinned, tags, use_count,
         is_external, pinned_order, source_app_path, note, created_at, last_used_at,
         image_width, image_height"
    )
}

fn register_history_functions(conn: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("dewclip_ocr_hits", 2, flags, |ctx| {
        let words: Arc<Vec<String>> = ctx.get_or_create_aux(1, |value| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
            Ok(serde_json::from_str(value.as_str()?)?)
        })?;
        let text = ctx.get_raw(0).as_str()?.to_lowercase();
        let hits: Vec<_> = words.iter().filter(|word| text.contains(word.as_str())).collect();
        Ok((!hits.is_empty()).then(|| serde_json::to_string(&hits).unwrap()))
    })?;
    conn.create_scalar_function("dewclip_decode", 1, flags, |ctx| {
        Ok(encryption::decrypt_stored_value(ctx.get_raw(0).as_str()?).ok())
    })?;
    conn.create_scalar_function("dewclip_decodable", 1, flags, |ctx| {
        let value = ctx.get_raw(0).as_str()?;
        Ok(!encryption::is_encrypted_value(value) || encryption::decrypt_stored_value(value).is_ok())
    })?;
    conn.create_scalar_function("dewclip_lower", 1, flags, |ctx| {
        Ok(ctx.get_raw(0).as_str_or_null()?.map(str::to_lowercase))
    })?;
    conn.create_scalar_function("dewclip_file_names_match", 2, flags, |ctx| {
        let content = ctx.get_raw(0).as_str_or_null()?;
        let term = ctx.get_raw(1).as_str()?;
        Ok(content.is_some_and(|content| file_names_match(content, term)))
    })
}

pub trait ClipboardRepository {
    fn save(
        &self,
        entry: &ClipboardEntry,
        data_dir: Option<&std::path::Path>,
    ) -> Result<i64, String>;
    fn get_history(
        &self,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
    ) -> Result<Vec<ClipboardEntry>, String>;
    fn get_history_sorted(
        &self,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
        sort_mode: ClipboardSortMode,
    ) -> Result<Vec<ClipboardEntry>, String> {
        let _ = sort_mode;
        self.get_history(limit, offset, content_type)
    }
    fn get_history_since(
        &self,
        since_timestamp: i64,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
    ) -> Result<Vec<ClipboardEntry>, String>;
    fn search(
        &self,
        query: &str,
        limit: i32,
        tag_only: bool,
        note_only: bool,
    ) -> Result<Vec<ClipboardEntry>, String>;
    fn delete(&self, id: i64, data_dir: Option<&std::path::Path>) -> Result<(), String>;
    fn clear(&self, data_dir: Option<&std::path::Path>) -> Result<(), String>;
    fn get_count(&self) -> Result<i64, String>;
    fn increment_use_count(&self, id: i64) -> Result<(), String>;
    fn touch_entry(&self, id: i64, timestamp: i64) -> Result<(), String>;
    fn toggle_pin(&self, id: i64, is_pinned: bool) -> Result<(), String>;
    fn update_pinned_order(&self, orders: Vec<(i64, i64)>) -> Result<(), String>;
    fn get_entry_by_id(&self, id: i64) -> Result<Option<ClipboardEntry>, String>;
    fn get_entry_by_content(
        &self,
        content: &str,
        content_type: Option<&str>,
    ) -> Result<Option<i64>, String>;
    fn update_entry_content(&self, id: i64, content: &str, preview: &str) -> Result<(), String>;
    fn update_entry_note(&self, id: i64, note: &str) -> Result<(), String>;
    fn get_entry_content(&self, id: i64) -> Result<Option<String>, String>;
    fn get_entry_content_full(&self, id: i64) -> Result<Option<(String, String)>, String>;
    fn get_ocr_text(&self, id: i64) -> Result<Option<String>, String>;
    fn get_entry_content_with_html(
        &self,
        id: i64,
    ) -> Result<Option<(String, String, Option<String>, i64)>, String>;
}

pub struct SqliteClipboardRepository {
    conn: Arc<Mutex<Connection>>,
    pub(crate) reader: Arc<Mutex<Connection>>,
    history_functions_registered: std::sync::OnceLock<()>,
}



impl SqliteClipboardRepository {
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { reader: conn.clone(), conn, history_functions_registered: std::sync::OnceLock::new() }
    }

    pub(crate) fn with_reader(conn: Arc<Mutex<Connection>>, path: &std::path::Path) -> rusqlite::Result<Self> {
        let reader = crate::database::open_read_only(path)?;
        reader.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA mmap_size=0; PRAGMA cache_size=-4096")?;
        register_history_functions(&reader)?;
        register_history_functions(&conn.lock().unwrap())?;
        Ok(Self { conn, reader: Arc::new(Mutex::new(reader)), history_functions_registered: ().into() })
    }

    pub fn encrypt_entry_with_conn(&self, conn: &Connection, id: i64) -> Result<(), String> {
        let (content_raw, preview_raw, html_raw, content_type, content_hash): (String, String, Option<String>, String, i64) =
            conn.query_row(
                "SELECT content, preview, html_content, content_type, content_hash FROM clipboard_history WHERE id = ?",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2).ok(), row.get(3)?, row.get(4)?)),
            ).map_err(|e| e.to_string())?;

        let content_plain = self.maybe_decrypt_text(&content_raw)?;
        let preview_plain = self.maybe_decrypt_text(&preview_raw)?;
        let html_plain = html_raw.map(|h| self.maybe_decrypt_text(&h)).transpose()?;

        let content_enc = self.maybe_encrypt_text(&content_plain)?;
        let preview_enc = self.maybe_encrypt_text(&preview_plain)?;
        let html_enc = html_plain.as_ref().map(|h| self.maybe_encrypt_text(h)).transpose()?;
        let new_hash = if is_text_type(&content_type) {
            calc_text_hash(&content_plain) as i64
        } else {
            content_hash
        };

        conn.execute(
            "UPDATE clipboard_history SET content = ?, preview = ?, html_content = ?, content_hash = ? WHERE id = ?",
            params![content_enc, preview_enc, html_enc, new_hash, id],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn decrypt_entry_with_conn(&self, conn: &Connection, id: i64) -> Result<(), String> {
        let (content_raw, preview_raw, html_raw, content_type, content_hash): (String, String, Option<String>, String, i64) =
            conn.query_row(
                "SELECT content, preview, html_content, content_type, content_hash FROM clipboard_history WHERE id = ?",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2).ok(), row.get(3)?, row.get(4)?)),
            ).map_err(|e| e.to_string())?;

        let any_encrypted = encryption::is_encrypted_value(&content_raw)
            || encryption::is_encrypted_value(&preview_raw)
            || html_raw
                .as_ref()
                .map(|h| encryption::is_encrypted_value(h))
                .unwrap_or(false);
        if !any_encrypted {
            return Ok(());
        }

        let content_plain = self.maybe_decrypt_text(&content_raw)?;
        let preview_plain = self.maybe_decrypt_text(&preview_raw)?;
        let html_plain = html_raw.map(|h| self.maybe_decrypt_text(&h)).transpose()?;
        let new_hash = if is_text_type(&content_type) {
            calc_text_hash(&content_plain) as i64
        } else {
            content_hash
        };

        conn.execute(
            "UPDATE clipboard_history SET content = ?, preview = ?, html_content = ?, content_hash = ? WHERE id = ?",
            params![
                encryption::encode_plain_for_storage(&content_plain),
                encryption::encode_plain_for_storage(&preview_plain),
                html_plain.as_deref().map(encryption::encode_plain_for_storage),
                new_hash,
                id
            ],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn sync_entry_tags_with_conn(
        &self,
        conn: &Connection,
        entry_id: i64,
        tags: &[String],
    ) -> Result<(), String> {
        conn.execute(
            "DELETE FROM entry_tags WHERE entry_id = ?",
            params![entry_id],
        )
        .map_err(|e| e.to_string())?;
        for tag in tags {
            let clean = tag.trim();
            if clean.is_empty() {
                continue;
            }
            conn.execute(
                "INSERT OR IGNORE INTO entry_tags (entry_id, tag) VALUES (?1, ?2)",
                params![entry_id, clean],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn maybe_encrypt_text(&self, value: &str) -> Result<String, String> {
        encryption::encrypt_for_storage(value)
    }

    fn maybe_decrypt_text(&self, value: &str) -> Result<String, String> {
        encryption::decrypt_stored_value(value)
    }

    pub(crate) fn validate_entry_with_conn(&self, conn: &Connection, id: i64) -> Result<(), String> {
        let (content, preview, html): (String, String, Option<String>) = conn.query_row(
            "SELECT content, preview, html_content FROM clipboard_history WHERE id = ?",
            [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).map_err(|e| e.to_string())?;
        self.maybe_decrypt_text(&content)?;
        self.maybe_decrypt_text(&preview)?;
        html.as_deref().map(|v| self.maybe_decrypt_text(v)).transpose()?;
        Ok(())
    }

    fn extract_rich_image_fallback_payload(html: &str) -> Option<String> {
        if let Some(start) = html.rfind(RICH_IMAGE_FALLBACK_PREFIX) {
            let marker_start = start + RICH_IMAGE_FALLBACK_PREFIX.len();
            if let Some(end_rel) = html[marker_start..].find(RICH_IMAGE_FALLBACK_SUFFIX) {
                let marker_end = marker_start + end_rel;
                let payload = html[marker_start..marker_end].trim();
                if !payload.is_empty() {
                    return Some(payload.to_string());
                }
            }
        }
        None
    }

    fn fallback_payload_to_path(payload: &str) -> Option<PathBuf> {
        let value = payload.trim();
        if value.is_empty() || value.starts_with("data:image/") {
            return None;
        }

        let path_raw = if value.starts_with("file://") {
            value.trim_start_matches("file://")
        } else {
            value
        };

        let path_without_drive_prefix =
            if path_raw.starts_with('/') && path_raw.chars().nth(2) == Some(':') {
                &path_raw[1..]
            } else {
                path_raw
            };

        let decoded_path = decode(path_without_drive_prefix)
            .map(|p| p.into_owned())
            .unwrap_or_else(|_| path_without_drive_prefix.to_string());

        if decoded_path.is_empty() {
            None
        } else {
            Some(PathBuf::from(decoded_path))
        }
    }

    fn collect_attachment_paths_for_cleanup(
        &self,
        content_raw: &str,
        html_raw: Option<&str>,
        is_external: bool,
        attachments_dir: &std::path::Path,
    ) -> Result<Vec<PathBuf>, String> {
        Self::attachment_paths(content_raw, html_raw, is_external, |path| {
            crate::database::managed_attachment(path, attachments_dir)
        })
    }

    pub(crate) fn attachment_paths(
        content_raw: &str,
        html_raw: Option<&str>,
        is_external: bool,
        owned: impl Fn(&std::path::Path) -> bool,
    ) -> Result<Vec<PathBuf>, String> {
        let mut paths = HashSet::new();

        let content = decode_for_cleanup(content_raw)?;
        // A Finder image can have a newline in its basename. A file list has
        // another absolute path after the line break.
        if is_external && owned(std::path::Path::new(content.as_ref()))
            && !content.lines().skip(1).any(|line| std::path::Path::new(line.trim()).is_absolute())
        {
            paths.insert(PathBuf::from(content.as_ref()));
        } else if is_external {
            for line in content.lines() {
                let path = PathBuf::from(line.trim());
                if owned(&path) {
                    paths.insert(path);
                }
            }
        }

        if let Some(html_raw_value) = html_raw {
            let html = decode_for_cleanup(html_raw_value)?;
            if let Some(payload) = Self::extract_rich_image_fallback_payload(&html) {
                if let Some(path) = Self::fallback_payload_to_path(&payload) {
                    if owned(&path) {
                        paths.insert(path);
                    }
                }
            }
            if html.contains("attachments") {
                let attributes = Arc::new(Mutex::new(Vec::new()));
                let sources = attributes.clone();
                htmd::HtmlToMarkdown::builder()
                    .add_handler(vec!["img"], move |_: &dyn htmd::element_handler::Handlers, element: htmd::Element<'_>| {
                        for attr in element.attrs {
                            if matches!(attr.name.local.as_ref(), "src" | "data-src" | "data-original" | "data-actualsrc") {
                                sources.lock().unwrap().push(attr.value.to_string());
                            }
                        }
                        None
                    })
                    .build().convert(&html).map_err(|e| e.to_string())?;
                for source in attributes.lock().unwrap().iter() {
                    if let Some(path) = Self::fallback_payload_to_path(source) {
                        if owned(&path) {
                            paths.insert(path);
                        }
                    }
                }
            }
        }

        Ok(paths.into_iter().collect())
    }

    fn list_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardEntry> {
        let tags: String = row.get(7)?;
        Ok(ClipboardEntry {
            id: row.get(0)?,
            content_type: row.get(1)?,
            content: row.get(2)?,
            html_content: None,
            source_app: row.get(3)?,
            timestamp: row.get(4)?,
            sort_at: row.get(4)?,
            preview: row.get(5)?,
            is_pinned: row.get::<_, i32>(6)? == 1,
            tags: serde_json::from_str(&tags).unwrap_or_default(),
            use_count: row.get(8)?,
            is_external: row.get::<_, i32>(9)? == 1,
            pinned_order: row.get(10)?,
            source_app_path: row.get(11)?,
            note: row.get(12)?,
            created_at: row.get(13)?,
            last_used_at: row.get(14)?,
            ocr_text: None,
            image_width: row.get(15)?,
            image_height: row.get(16)?,
            ocr_match: row.get(17)?,
            file_preview_exists: true,
        })
    }

    fn has_protected_history_sql() -> String {
        let encoded = super::migrations::encoded_history_filter();
        format!("SELECT EXISTS(SELECT 1 FROM clipboard_history WHERE {encoded}
            AND (content GLOB 'enc1:*' OR preview GLOB 'enc1:*'
                 OR content GLOB 'dpapi:*' OR preview GLOB 'dpapi:*'))")
    }

    fn history_page_sql(kind: Option<&str>, mode: ClipboardSortMode, check_keys: bool) -> String {
        let order = mode.order_clause();
        let columns = history_columns("id");
        let filter = type_filter_sql(kind);
        let readable = if check_keys { HISTORY_READABLE } else { "1" };
        format!(
            "SELECT {columns}, 0 FROM clipboard_history
             WHERE {filter} AND (:since IS NULL OR sort_at > :since) AND {readable}
             ORDER BY {order} LIMIT :limit OFFSET :offset"
        )
    }

    fn fetch_history(
        conn: &rusqlite::Transaction<'_>,
        since: Option<i64>,
        limit: i32,
        offset: i32,
        kind: Option<&str>,
        mode: ClipboardSortMode,
    ) -> rusqlite::Result<Vec<ClipboardEntry>> {
        // 与分页共用快照。无密文时只沿排序索引跳过前面的记录。
        let check_keys = offset == 0 || conn.prepare_cached(&Self::has_protected_history_sql())?
            .query_row([], |row| row.get::<_, bool>(0))?;
        let sql = Self::history_page_sql(kind, mode, check_keys);
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! { ":kind": kind, ":since": since, ":limit": limit, ":offset": offset },
            Self::list_row,
        )?;
        rows.collect()
    }

    fn history_connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.ensure_history_functions(&conn)?;
        Ok(conn)
    }

    fn ensure_history_functions(&self, conn: &Connection) -> Result<(), String> {
        if self.history_functions_registered.get().is_none() {
            register_history_functions(conn).map_err(|e| e.to_string())?;
            self.history_functions_registered
                .set(())
                .expect("registration holds the connection lock");
        }
        Ok(())
    }

    fn load_history(
        &self,
        since: Option<i64>,
        limit: i32,
        offset: i32,
        kind: Option<&str>,
        mode: ClipboardSortMode,
    ) -> Result<Vec<ClipboardEntry>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.ensure_history_functions(&conn)?;
        let snapshot = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        Self::fetch_history(&snapshot, since, limit.max(0), offset.max(0), kind, mode)
            .map_err(|e| e.to_string())
    }

    pub fn history_with_session(
        &self,
        session: Vec<&ClipboardEntry>,
        limit: i32,
        offset: i32,
        kind: Option<&str>,
        mode: ClipboardSortMode,
    ) -> Result<Vec<ClipboardEntry>, String> {
        if limit <= 0 {
            return Ok(Vec::new());
        }
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.history_with_session_from(&conn, session, limit, offset, kind, mode)
    }

    pub(crate) fn history_with_session_from(
        &self,
        conn: &Connection,
        mut session: Vec<&ClipboardEntry>,
        limit: i32,
        offset: i32,
        kind: Option<&str>,
        mode: ClipboardSortMode,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.ensure_history_functions(conn)?;
        let offset = offset.max(0);
        let result = (|| -> rusqlite::Result<Vec<ClipboardEntry>> {
            // Ranking and fetching must see the same committed rows.
            let snapshot = conn.unchecked_transaction()?;
            let conn = &snapshot;
            session.retain(|entry| matches_type(entry, kind));
            if session.is_empty() {
                return Self::fetch_history(conn, None, limit, offset, kind, mode);
            }
            {
                // A legacy positive ID can also be present in memory. The
                // database wins before ranking so that pages contain unique IDs.
                let mut exists = conn.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM clipboard_history WHERE id = ?)",
                )?;
                let mut unique = HashSet::new();
                let mut keep = Vec::with_capacity(session.len());
                for entry in session {
                    if entry.id == 0
                        || (unique.insert(entry.id)
                            && (entry.id < 0
                                || !exists.query_row([entry.id], |row| row.get::<_, bool>(0))?))
                    {
                        keep.push(entry);
                    }
                }
                session = keep;
                session.sort_by(|a, b| mode.compare(a, b));
            }

            // Rank the session rows without returning any earlier database
            // payloads. Both queries use the same readability filter.
            let mut left = 0;
            let mut right = session.len().min(offset as usize);
            if right > 0 {
                let key_filter = if mode == ClipboardSortMode::Recent {
                    "(sort_at, id) > (:sort_at, :id)".to_owned()
                } else {
                    format!(
                        "(is_pinned, {}, sort_at, id) > (:pinned, :primary, :sort_at, :id)",
                        mode.sort_expression()
                    )
                };
                let filter = type_filter_sql(kind);
                let sql = format!(
                    "SELECT count(*) FROM clipboard_history
                     WHERE {filter} AND {key_filter} AND {HISTORY_READABLE}"
                );
                let mut rank = conn.prepare_cached(&sql)?;
                while left < right {
                    let mid = left + (right - left) / 2;
                    let (pinned, primary, sort_at, id) = mode.key(session[mid]);
                    let db_before: usize = if mode == ClipboardSortMode::Recent {
                        rank.query_row(rusqlite::named_params! { ":kind": kind, ":sort_at": sort_at, ":id": id }, |row| row.get(0))?
                    } else {
                        rank.query_row(rusqlite::named_params! {
                            ":kind": kind, ":pinned": pinned, ":primary": primary, ":sort_at": sort_at, ":id": id,
                        }, |row| row.get(0))?
                    };
                    if mid + db_before < offset as usize {
                        left = mid + 1;
                    } else {
                        right = mid;
                    }
                }
            }
            let database =
                Self::fetch_history(conn, None, limit, offset - left as i32, kind, mode)?;
            let mut database = database.into_iter().peekable();
            let mut session = session.into_iter().skip(left).peekable();
            let mut page = Vec::new();
            while page.len() < limit as usize {
                match (database.peek(), session.peek()) {
                    (Some(a), Some(b)) if mode.compare(a, b).is_le() => {
                        page.extend(database.next())
                    }
                    (_, Some(_)) => page.extend(session.next().cloned()),
                    (Some(_), None) => page.extend(database.next()),
                    (None, None) => break,
                }
            }
            Ok(page)
        })();
        result.map_err(|e| e.to_string())
    }


    pub fn save_with_conn(
        &self,
        conn: &Connection,
        entry: &ClipboardEntry,
        data_dir: Option<&std::path::Path>,
        precomputed_content_hash: Option<i64>,
    ) -> Result<i64, String> {
        if entry.id > 0 { self.validate_entry_with_conn(conn, entry.id)?; }
        let stored = self.prepare_capture(entry, data_dir, precomputed_content_hash)?;
        let transaction = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        if entry.id > 0 {
            self.queue_replaced_attachments(&transaction, entry.id, data_dir, &stored.content, stored.html_content.as_deref())?;
        }
        let id = Self::write_capture_row(&transaction, entry, &stored)?;
        self.sync_entry_tags_with_conn(&transaction, id, &stored.tags)?;
        transaction.commit().map_err(|e| e.to_string())?;
        Ok(id)
    }

    fn prepare_capture(
        &self, entry: &ClipboardEntry, data_dir: Option<&std::path::Path>,
        precomputed_content_hash: Option<i64>,
    ) -> Result<StoredCapture, String> {
        // Encrypt only when explicitly marked as sensitive
        let should_encrypt = has_sensitive_tag(&entry.tags);
        let (final_content, is_external) = Self::capture_storage_content(entry, data_dir)?;
        let content_hash = precomputed_content_hash
            .unwrap_or_else(|| Self::capture_hash(entry, &final_content));
        let encode = |value: &str| {
            if should_encrypt {
                self.maybe_encrypt_text(value)
            } else {
                Ok(encryption::encode_plain_for_storage(value))
            }
        };
        Ok(StoredCapture {
            content: encode(&final_content)?,
            preview: encode(&entry.preview)?,
            html_content: entry.html_content.as_deref().map(encode).transpose()?,
            content_hash,
            is_external,
            tags: Self::clean_capture_tags(&entry.tags),
        })
    }

    fn capture_storage_content(
        entry: &ClipboardEntry, data_dir: Option<&std::path::Path>,
    ) -> Result<(String, bool), String> {
        let mut final_content = entry.content.clone();
        let mut final_is_external = entry.is_external;

        // Externalize image if possible
        if entry.content_type == "image" && entry.content.starts_with("data:image/") {
            if let Some(dir) = data_dir {
                if let Some(path) = save_image_to_file(&entry.content, dir) {
                    final_content = path;
                    final_is_external = true;
                }
            }
        }

        // A session-only image (persistence off) sits under session/, which is
        // swept once no session entry shows it. Pinning or tagging moves the
        // entry here, so give the database its own copy in attachments/.
        if entry.content_type == "image" && !final_content.starts_with("data:") {
            if let Some(dir) = data_dir {
                let path = std::path::Path::new(&final_content);
                if path.starts_with(crate::app::data_directory::session_storage_root(dir))
                    || path.starts_with(dir.join("session"))
                {
                    let extension = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or("png");
                    let copied = if path.parent().is_some_and(crate::database::is_image_backup_dir) {
                        crate::database::copy_named_image(path, &dir.join("attachments"), None)
                            .map(|(path, _)| path.to_string_lossy().into_owned())
                    } else {
                        std::fs::read(path).ok().and_then(|bytes| save_image_bytes_to_file_with_extension(&bytes, dir, extension))
                    };
                    final_content = copied.ok_or("attachment_copy_failed")?;
                    final_is_external = true;
                }
            }
        }
        Ok((final_content, final_is_external))
    }

    fn capture_hash(entry: &ClipboardEntry, final_content: &str) -> i64 {
        if entry.content_type == "image" {
            calc_image_hash(final_content).unwrap_or(0)
        } else {
            calc_text_hash(final_content) as i64
        }
    }

    fn clean_capture_tags(tags: &[String]) -> Vec<String> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut cleaned_tags: Vec<String> = Vec::new();
        for tag in tags {
            let t = tag.trim();
            if t.is_empty() {
                continue;
            }
            let t_owned = t.to_string();
            if seen.insert(t_owned.clone()) {
                cleaned_tags.push(t_owned);
            }
        }
        cleaned_tags
    }

    fn write_capture_row(
        transaction: &rusqlite::Transaction<'_>, entry: &ClipboardEntry, stored: &StoredCapture,
    ) -> Result<i64, String> {
        let created_at = if entry.created_at > 0 {
            entry.created_at
        } else {
            entry.timestamp
        };
        let sort_at = if entry.sort_at > 0 {
            entry.sort_at
        } else {
            entry.timestamp
        };

        let id = if entry.id > 0 {
            // Update existing entry (Move to top logic)
            let updated = transaction.execute(
                "UPDATE clipboard_history SET 
                    content_type = ?1, 
                    content = ?2, 
                    html_content = ?3, 
                    source_app = ?4, 
                    timestamp = ?5, 
                    sort_at = ?5,
                    preview = ?6, 
                    ocr_text = CASE WHEN content_type = 'image' AND content_hash <> ?7 THEN NULL ELSE ocr_text END,
                    content_hash = ?7,
                    tags = ?8, 
                    is_external = ?9,
                    source_app_path = ?10,
                    image_width = ?13, image_height = ?14,
                    use_count = use_count + 1
                 WHERE id = ?11 AND created_at = ?12",
                params![
                    entry.content_type,
                    stored.content,
                    stored.html_content,
                    entry.source_app,
                    sort_at,
                    stored.preview,
                    stored.content_hash,
                    serde_json::to_string(&stored.tags).unwrap_or_else(|_| "[]".to_string()),
                    if stored.is_external { 1 } else { 0 },
                    entry.source_app_path.as_deref(),
                    entry.id,
                    entry.created_at,
                    entry.image_width, entry.image_height,
                ],
            )
            .map_err(|e| e.to_string())?;
            if updated != 1 {
                return Err("clipboard entry disappeared before it was saved".into());
            }
            entry.id
        } else {
            // Insert new entry
            transaction.execute(
                "INSERT INTO clipboard_history (content_type, content, html_content, source_app, timestamp, created_at, last_used_at, sort_at, preview, is_pinned, content_hash, tags, is_external, pinned_order, source_app_path, note, use_count, image_width, image_height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    entry.content_type,
                    stored.content,
                    stored.html_content,
                    entry.source_app,
                    sort_at,
                    created_at,
                    entry.last_used_at,
                    sort_at,
                    stored.preview,
                    if entry.is_pinned { 1 } else { 0 },
                    stored.content_hash,
                    serde_json::to_string(&stored.tags).unwrap_or_else(|_| "[]".to_string()),
                    if stored.is_external { 1 } else { 0 },
                    entry.pinned_order,
                    entry.source_app_path.as_deref(),
                    entry.note,
                    entry.use_count, entry.image_width, entry.image_height,
                ],
            ).map_err(|e| e.to_string())?;

            transaction.last_insert_rowid()
        };
        Ok(id)
    }

    pub fn delete_with_conn(
        &self,
        conn: &Connection,
        id: i64,
        data_dir: Option<&std::path::Path>,
    ) -> Result<(), String> {
        self.delete_entries(conn, &[id], data_dir, now_ms())
    }

    pub(crate) fn delete_if_current(
        &self,
        entry: EntryIdentity,
        data_dir: Option<&std::path::Path>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Ok(Self::mutate_if_current(&conn, entry, |tx| {
            self.delete_entries_in(tx, &[entry.id], data_dir, now_ms())
        })? == Some(1))
    }

    #[cfg(test)]
    pub(crate) fn set_pin_if_current(&self, entry: EntryIdentity, pinned: bool) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.set_pin_if_current_with_conn(&conn, entry, pinned)
    }

    pub(crate) fn set_pin_if_current_with_conn(
        &self, conn: &Connection, entry: EntryIdentity, pinned: bool,
    ) -> Result<bool, String> {
        Ok(Self::mutate_if_current(conn, entry, |tx| {
            self.toggle_pin_with_conn(tx, entry.id, pinned)
        })?.is_some())
    }

    pub(crate) fn record_use_if_current(&self, entry: EntryIdentity) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE clipboard_history SET use_count = use_count + 1, last_used_at = ?1
             WHERE id = ?2 AND created_at = ?3",
            params![now_ms(), entry.id, entry.created_at],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Only the capture that supplied the pasted data may be changed.
    pub(crate) fn apply_paste_history(
        &self,
        entry: EntryIdentity,
        delete_after_use: bool,
        move_to_top: bool,
        data_dir: Option<&std::path::Path>,
    ) -> Result<Option<PasteHistoryChange>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Self::mutate_if_current(&conn, entry, |tx| {
            let now = now_ms();
            if delete_after_use && self.get_entry_by_id_with_conn(tx, entry.id)?
                .is_some_and(|current| !current.is_pinned && current.tags.is_empty())
            {
                self.delete_entries_in(tx, &[entry.id], data_dir, now + PASTED_ATTACHMENT_GRACE_MS)?;
                return Ok(PasteHistoryChange::Deleted);
            }
            tx.execute(
                "UPDATE clipboard_history SET use_count = use_count + 1, last_used_at = ?1,
                 timestamp = CASE WHEN ?3 THEN ?1 ELSE timestamp END,
                 sort_at = CASE WHEN ?3 THEN ?1 ELSE sort_at END WHERE id = ?2",
                params![now, entry.id, move_to_top],
            ).map_err(|e| e.to_string())?;
            Ok(if move_to_top { PasteHistoryChange::MovedToTop } else { PasteHistoryChange::Used })
        })
    }

    /// Deletes rows only while each is still the entry the user confirmed:
    /// same ID (SQLite can reuse the highest one), same capture time, same pin
    /// state. All or nothing, in one transaction; returns the rows deleted.
    pub fn delete_confirmed(
        &self,
        entries: &[ConfirmedEntry],
        data_dir: Option<&std::path::Path>,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for entry in entries {
            let current = tx
                .query_row(
                    "SELECT created_at, is_pinned FROM clipboard_history WHERE id = ?",
                    [entry.id],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if current != Some((entry.created_at, entry.is_pinned)) {
                return Err(SELECTION_CHANGED.to_string());
            }
        }
        let ids: Vec<i64> = entries.iter().map(|entry| entry.id).collect();
        let deleted = self.delete_entries_in(&tx, &ids, data_dir, now_ms())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(deleted)
    }

    /// What a selection refers to now: ID, capture time and pin state of the
    /// rows that still exist.
    pub fn entry_states(&self, ids: &[i64]) -> Result<Vec<ConfirmedEntry>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        let snapshot = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut stmt = snapshot
            .prepare_cached("SELECT created_at, is_pinned FROM clipboard_history WHERE id = ?")
            .map_err(|e| e.to_string())?;
        let mut states = Vec::new();
        for &id in ids {
            let state = stmt
                .query_row([id], |row| {
                    Ok(ConfirmedEntry { id, created_at: row.get(0)?, is_pinned: row.get(1)? })
                })
                .optional()
                .map_err(|e| e.to_string())?;
            states.extend(state);
        }
        Ok(states)
    }

    fn delete_entries(
        &self,
        conn: &Connection,
        ids: &[i64],
        data_dir: Option<&std::path::Path>,
        deadline: i64,
    ) -> Result<(), String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        self.delete_entries_in(&tx, ids, data_dir, deadline)?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// The deletion itself, inside the caller's transaction. Files are only
    /// queued for the sweep, which checks history, favorites and session
    /// references before removing any.
    fn delete_entries_in(
        &self,
        tx: &Connection,
        ids: &[i64],
        data_dir: Option<&std::path::Path>,
        deadline: i64,
    ) -> Result<usize, String> {
        let mut deleted = 0;
        let mut files = Vec::new();
        let mut all_readable = true;
        let attachments = data_dir.map(|dir| dir.join("attachments"));
        for id in ids {
            if let Some(dir) = &attachments {
                let raw = tx
                    .query_row(
                        "SELECT content, html_content,
                            is_external = 1 OR content_type IN ('image', 'video', 'file', 'audio'),
                            preview FROM clipboard_history WHERE id = ?",
                        [id],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, bool>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if let Some((content, html, external, preview)) = raw {
                    match decode_for_cleanup(&preview).and_then(|_| {
                        self.collect_attachment_paths_for_cleanup(
                            &content,
                            html.as_deref(),
                            external,
                            dir,
                        )
                    }) {
                        Ok(paths) => files.extend(paths),
                        Err(_) => all_readable = false,
                    }
                }
            }
            deleted += tx
                .execute("DELETE FROM clipboard_history WHERE id = ?", [id])
                .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM entry_tags WHERE entry_id = ?", [id])
                .map_err(|e| e.to_string())?;
        }
        if all_readable {
            Self::queue_attachment_deletions(tx, &files, deadline)?;
        }
        Ok(deleted)
    }

    fn queue_replaced_attachments(
        &self, conn: &Connection, id: i64, data_dir: Option<&std::path::Path>,
        new_content: &str, new_html: Option<&str>,
    ) -> Result<(), String> {
        let root = data_dir.or_else(|| conn.path().and_then(|p| std::path::Path::new(p).parent()));
        let Some(root) = root else { return Ok(()); };
        let (content, html, external) = conn.query_row(
            "SELECT CASE WHEN content IS NOT ?2 THEN content ELSE '' END,
                    CASE WHEN html_content IS NOT ?3 THEN html_content END,
                    content IS NOT ?2 AND (is_external = 1 OR content_type IN ('image', 'video', 'file', 'audio'))
             FROM clipboard_history WHERE id = ?1",
            params![id, new_content, new_html],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, bool>(2)?)),
        ).map_err(|e| e.to_string())?;
        if external || html.is_some() {
            let paths = self.collect_attachment_paths_for_cleanup(&content, html.as_deref(), external, &root.join("attachments"))?;
            Self::queue_attachment_deletions(conn, &paths, now_ms())?;
        }
        Ok(())
    }

    pub(crate) fn queue_attachment_deletions(
        conn: &Connection,
        files: &[PathBuf],
        deadline: i64,
    ) -> Result<(), String> {
        let mut stmt = conn.prepare(
            "INSERT INTO pending_attachment_deletions (path, delete_after) VALUES (?1, ?2)
             ON CONFLICT(path) DO UPDATE SET delete_after = MAX(delete_after, excluded.delete_after)",
        ).map_err(|e| e.to_string())?;
        for path in files {
            stmt.execute(params![
                path.to_str().ok_or("invalid attachment path")?,
                deadline
            ])
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn queue_favorite_attachment_deletions(
        &self,
        conn: &Connection,
        data_dir: &std::path::Path,
        html: Option<&str>,
    ) -> Result<(), String> {
        if html.is_some() {
            let paths = self.collect_attachment_paths_for_cleanup(
                "",
                html,
                false,
                &data_dir.join("attachments"),
            )?;
            Self::queue_attachment_deletions(conn, &paths, now_ms())?;
        }
        Ok(())
    }

    fn disk_attachments(data_dir: &std::path::Path) -> std::io::Result<Vec<(PathBuf, std::fs::Metadata)>> {
        let folder = data_dir.join("attachments");
        match folder.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(Vec::new()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        }
        let mut files = Vec::new();
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            let metadata = path.symlink_metadata()?;
            if metadata.is_file() && path.to_str().is_some() {
                files.push((path, metadata));
            } else if metadata.is_dir() && crate::database::is_image_backup_dir(&path) {
                for child in std::fs::read_dir(path)? {
                    let child = child?.path();
                    let metadata = child.symlink_metadata()?;
                    if metadata.is_file() && child.to_str().is_some() {
                        files.push((child, metadata));
                    }
                }
            }
        }
        Ok(files)
    }

    pub(crate) fn referenced_attachment_bytes(
        &self, conn: &Connection, data_dir: &std::path::Path,
    ) -> crate::error::AppResult<u64> {
        let files = Self::disk_attachments(data_dir)?;
        if files.is_empty() { return Ok(0); }
        let paths: Vec<_> = files.iter().map(|(path, _)| path.clone()).collect();
        let patterns = AttachmentNames::new(&paths)?;
        let (referenced, _) = self.stored_attachment_references(conn, &patterns, files.len())?;
        Ok(referenced.into_iter().map(|index| files[index].1.len()).sum())
    }

    pub(crate) fn disk_reconciliation_candidates(
        &self, conn: &Connection, data_dir: &std::path::Path,
    ) -> Result<Vec<PathBuf>, String> {
        let mut stmt = conn.prepare("SELECT path FROM pending_attachment_deletions")
            .map_err(|e| e.to_string())?;
        let queued = stmt.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(|e| e.to_string())?.collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(|e| e.to_string())?;
        let mut candidates = Vec::new();
        for (path, metadata) in Self::disk_attachments(data_dir).map_err(|e| e.to_string())? {
            if queued.contains(&path) {
                continue;
            }
            let modified = metadata.modified().map_err(|e| e.to_string())?;
            if modified.elapsed().is_ok_and(|age| age >= std::time::Duration::from_secs(86400)) {
                candidates.push(path);
            }
        }
        Ok(candidates)
    }

    pub fn sweep_attachment_deletions<'a>(
        &self,
        conn: &Connection,
        data_dir: &std::path::Path,
        mut session_files: Vec<PathBuf>,
        session: impl Iterator<Item = &'a ClipboardEntry>,
    ) -> Result<(), String> {
        let folder = data_dir.join("attachments");
        let mut stmt = conn.prepare(
            "SELECT path FROM pending_attachment_deletions WHERE delete_after <= ? ORDER BY delete_after",
        ).map_err(|e| e.to_string())?;
        let paths = stmt
            .query_map([now_ms()], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let pending: HashSet<_> = if folder.symlink_metadata().is_ok_and(|meta| !meta.is_dir()) {
            HashSet::new()
        } else {
            paths
                .into_iter()
                .filter(|path| crate::database::managed_attachment(path, &folder))
                .collect()
        };
        session_files.extend(pending.iter().cloned());
        if session_files.is_empty() {
            return Ok(());
        }
        let patterns = AttachmentNames::new(&session_files)?;
        let mut session_references = HashSet::new();
        for entry in session {
            patterns.references(&entry.content, &mut session_references);
            if let Some(html) = &entry.html_content {
                patterns.references(html, &mut session_references);
            }
        }
        if session_references.len() == session_files.len() {
            return Ok(());
        }
        let (stored, unknown) = self.stored_attachment_references(conn, &patterns, session_files.len())
            .map_err(|error| error.to_string())?;
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (index, path) in session_files.into_iter().enumerate() {
            // A file a capture has not committed yet stays queued for the next sweep.
            if crate::database::is_attachment_pending(&path) || session_references.contains(&index) {
                continue;
            }
            if !stored.contains(&index) {
                if unknown {
                    if pending.contains(&path) {
                        Self::queue_attachment_deletions(&tx, &[path], now_ms() + 86_400_000)?;
                    }
                    continue;
                }
                crate::app::commands::thumbnail_cmd::remove_cached_thumbnails(&path);
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        if let Some(parent) = path.parent().filter(|p| crate::database::is_image_backup_dir(p)) {
                            let _ = std::fs::remove_dir(parent);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            // A remaining persistent owner will enqueue this file when it
            // leaves, while a session reference may disappear from memory.
            if pending.contains(&path) {
                tx.execute(
                    "DELETE FROM pending_attachment_deletions WHERE path = ?",
                    [path.to_string_lossy()],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    fn stored_attachment_references(
        &self, conn: &Connection, patterns: &AttachmentNames, count: usize,
    ) -> rusqlite::Result<(HashSet<usize>, bool)> {
        let mut referenced = HashSet::new();
        let mut unknown = false;
        let mut stmt = conn.prepare(
            "SELECT content, html_content, preview, 1, 0,
                    CASE WHEN content_type IN ('text', 'code', 'url', 'rich_text') THEN content_hash END FROM clipboard_history
             UNION ALL SELECT content, html_content, preview, is_encrypted,
                    content_type IN ('image', 'video', 'file'), NULL FROM favorites",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let content = row.get_ref(0)?.as_str()?;
            let html = row.get_ref(1)?.as_str_or_null()?;
            let envelope: bool = row.get(3)?;
            let favorite_media: bool = row.get(4)?;
            let decode = |value| if envelope { decode_for_cleanup(value) } else { Ok(std::borrow::Cow::Borrowed(value)) };
            let content = match decode(content) {
                Ok(content) => Some(content),
                Err(_) => {
                    let preview = row.get_ref(2)?.as_str()?;
                    let hash: Option<i64> = row.get(5)?;
                    // 预览可能被截断，只有与完整正文的哈希一致时才能代替正文。
                    decode(preview).ok().filter(|text| Some(calc_text_hash(text) as i64) == hash)
                }
            };
            if let Some(content) = content {
                if favorite_media {
                    for path in content.lines().filter(|p| p.starts_with("file://") || std::path::Path::new(p).is_absolute()) {
                        patterns.references(path, &mut referenced);
                    }
                } else {
                    patterns.references(&content, &mut referenced);
                }
            } else {
                unknown = true;
            }
            if let Some(html) = html {
                match decode(html) {
                    Ok(html) => patterns.references(&html, &mut referenced),
                    Err(_) => unknown = true,
                }
            }
            if referenced.len() == count { break; }
        }
        Ok((referenced, unknown))
    }

    pub fn delete_metadata_with_conn(&self, conn: &Connection, id: i64) -> Result<(), String> {
        self.validate_entry_with_conn(conn, id)?;
        conn.execute("DELETE FROM clipboard_history WHERE id = ?", params![id])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM entry_tags WHERE entry_id = ?", params![id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Return every textual candidate so a different rich-text format cannot
    /// hide a later match. Callers verify decrypted content and HTML.
    pub fn find_text_candidates_with_conn(&self, conn: &Connection, content: &str) -> Result<Vec<i64>, String> {
        self.find_text_capture_candidates(conn, content, calc_text_hash(content) as i64)
    }

    pub(crate) fn find_text_capture_candidates(
        &self,
        conn: &Connection,
        content: &str,
        hash: i64,
    ) -> Result<Vec<i64>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, sort_at FROM clipboard_history
             WHERE content_type IN ('text','code','url','rich_text') AND content_hash = ?1
             UNION ALL
             SELECT id, sort_at FROM clipboard_history
             WHERE content_type IN ('text','code','url','rich_text') AND content_hash = 0
               AND ?1 <> 0 AND content IN (?2, ?3)
             ORDER BY sort_at DESC, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![hash, content, format!("plain:{content}")], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<i64>, _>>()
            .map_err(|e| e.to_string())
    }

    pub(crate) fn find_image_capture_candidate(
        &self,
        conn: &Connection,
        content: &str,
        hash: Option<i64>,
    ) -> Result<Option<i64>, String> {
        let named = |value: &str| std::path::Path::new(value).parent().is_some_and(crate::database::is_image_backup_dir);
        let mut statement = conn.prepare(
            "SELECT id, content FROM (
                SELECT id, content, sort_at FROM clipboard_history
                WHERE content_type = 'image' AND content_hash = ?1 AND ?1 <> 0
                UNION ALL
                SELECT id, content, sort_at FROM clipboard_history
                WHERE content_type = 'image' AND content_hash = 0 AND content = ?2
             ) ORDER BY sort_at DESC, id DESC",
        ).map_err(|e| e.to_string())?;
        let mut matches = statement.query(params![hash, content]).map_err(|e| e.to_string())?;
        while let Some(row) = matches.next().map_err(|e| e.to_string())? {
            let stored: String = row.get(1).map_err(|e| e.to_string())?;
            let path = decode_for_cleanup(&stored)?;
            // Equal bytes can be two different Finder files. Keep both names.
            if content == path || (!named(content) && !named(&path)) {
                return row.get(0).map(Some).map_err(|e| e.to_string());
            }
        }
        Ok(None)
    }

    pub(crate) fn store_capture_html(
        &self,
        conn: &Connection,
        version: &crate::domain::models::EntryVersion,
        original: &str,
        html: String,
        data_dir: Option<&std::path::Path>,
    ) -> Result<Option<ClipboardEntry>, String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let Some(mut entry) = self.get_entry_by_id_with_conn(&tx, version.id)? else {
            return Ok(None);
        };
        if !version.matches(&entry) || entry.html_content.as_deref() != Some(original) {
            return Ok(None);
        }
        let stored = if has_sensitive_tag(&entry.tags) {
            self.maybe_encrypt_text(&html)?
        } else {
            encryption::encode_plain_for_storage(&html)
        };
        self.queue_replaced_attachments(&tx, entry.id, data_dir, &entry.content, Some(&stored))?;
        tx.execute(
            "UPDATE clipboard_history SET html_content = ?1 WHERE id = ?2",
            params![stored, entry.id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        entry.html_content = Some(html);
        Ok(Some(entry))
    }

    pub(crate) fn store_ocr_for_version(
        &self,
        conn: &Connection,
        version: &crate::domain::models::EntryVersion,
        text: &str,
    ) -> Result<bool, String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        if !self
            .get_entry_by_id_with_conn(&tx, version.id)?
            .is_some_and(|entry| version.matches(&entry))
        {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE clipboard_history SET ocr_text = ?1 WHERE id = ?2",
            params![text, version.id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed == 1)
    }

    pub(crate) fn get_ocr_text_with_conn(
        &self,
        conn: &Connection,
        id: i64,
    ) -> Result<Option<String>, String> {
        conn.query_row(
            "SELECT ocr_text FROM clipboard_history WHERE id = ?1",
            params![id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(|e| e.to_string())
    }

    pub(crate) fn refresh_file_preview(
        &self,
        conn: &Connection,
        id: i64,
        timestamp: i64,
        image_hash: Option<i64>,
    ) -> Result<(), String> {
        conn.execute(
            "UPDATE clipboard_history SET timestamp = ?1, sort_at = ?1,
                content_hash = COALESCE(?2, content_hash),
                ocr_text = CASE WHEN ?2 IS NOT NULL THEN NULL ELSE ocr_text END
             WHERE id = ?3",
            params![timestamp, image_hash, id],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    pub fn find_by_content_with_conn(
        &self,
        conn: &Connection,
        content: &str,
        content_type: Option<&str>,
    ) -> Result<Option<i64>, String> {
        if content_type == Some("image") {
            return self.find_image_capture_candidate(conn, content, calc_image_hash(content));
        }

        let hash = calc_text_hash(content) as i64;

        if matches!(content_type, Some("file" | "video")) {
            return conn.query_row(
                "SELECT id FROM clipboard_history WHERE content_type=?1 AND content_hash=?2
                 UNION ALL SELECT id FROM clipboard_history
                 WHERE content_type IN ('file','video') AND content_type=?1 AND content=?3 LIMIT 1",
                params![content_type, hash, content], |row| row.get(0),
            ).optional().map_err(|error| error.to_string());
        }
        if let Some(ct) = content_type {
            let mut stmt = conn.prepare(
                "SELECT id FROM clipboard_history \
                 WHERE (content_type = ? AND content_hash = ?) OR (content_type = ? AND content = ?)",
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt
                .query(params![ct, hash, ct, content])
                .map_err(|e| e.to_string())?;
            if let Some(row) = rows.next().map_err(|e| e.to_string())? {
                Ok(Some(row.get(0).map_err(|e| e.to_string())?))
            } else {
                Ok(None)
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id FROM clipboard_history \
                 WHERE ((content_type IN ('text', 'rich_text', 'code', 'url')) AND content_hash = ?) OR content = ?",
            ).map_err(|e| e.to_string())?;
            let mut rows = stmt
                .query(params![hash, content])
                .map_err(|e| e.to_string())?;
            if let Some(row) = rows.next().map_err(|e| e.to_string())? {
                Ok(Some(row.get(0).map_err(|e| e.to_string())?))
            } else {
                Ok(None)
            }
        }
    }

    pub(crate) fn prune_history_batch(
        &self,
        conn: &Connection,
        data_dir: &std::path::Path,
        cutoff: Option<i64>,
        batch_size: u32,
    ) -> crate::error::AppResult<Vec<EntryIdentity>> {
        let tx = conn.unchecked_transaction()?;
        let identities: Vec<_> = {
            let activity = if cutoff.is_some() {
                "AND sort_at < ?1 AND last_used_at < ?1 AND created_at < ?1"
            } else {
                "AND ?1 IS NULL"
            };
            let mut stmt = tx.prepare_cached(&format!(
                "SELECT id, created_at FROM clipboard_history AS history INDEXED BY idx_clipboard_history_recent
                 WHERE {DELETABLE_HISTORY} {activity}
                 ORDER BY sort_at ASC, id ASC LIMIT ?2",
            ))?;
            let rows = stmt.query_map(params![cutoff, batch_size], |row| {
                Ok(EntryIdentity { id: row.get(0)?, created_at: row.get(1)? })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if !identities.is_empty() {
            let ids: Vec<_> = identities.iter().map(|entry| entry.id).collect();
            self.delete_entries_in(&tx, &ids, Some(data_dir), now_ms())?;
        }
        tx.commit()?;
        Ok(identities)
    }

    /// A lower bound: whole pages outside history and the stored text of
    /// protected rows. A history page can hold both protected and ordinary rows.
    pub(crate) fn protected_history_bytes(
        &self,
        conn: &Connection,
        attachments: &std::path::Path,
        max_bytes: u64,
    ) -> crate::error::AppResult<u64> {
        let base: u64 = conn.query_row(
            "SELECT COALESCE(SUM(pgsize), 0) FROM dbstat
             WHERE aggregate = TRUE AND name NOT IN (
                SELECT name FROM sqlite_schema
                 WHERE tbl_name IN ('clipboard_history', 'pending_attachment_deletions')
             )",
            [],
            |row| row.get(0),
        )?;
        let mut bytes = base;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT content, html_content, is_external = 1 OR content_type IN ('image', 'video', 'file', 'audio'),
                    length(CAST(content AS BLOB)) + COALESCE(length(CAST(html_content AS BLOB)), 0)
                    + length(CAST(preview AS BLOB)) + COALESCE(length(CAST(tags AS BLOB)), 0)
                    + COALESCE(length(CAST(note AS BLOB)), 0) + COALESCE(length(CAST(ocr_text AS BLOB)), 0)
             FROM clipboard_history AS history WHERE NOT COALESCE(({DELETABLE_HISTORY}), FALSE)
             UNION ALL
             SELECT content, html_content, content_type IN ('image', 'video', 'file'), 0
             FROM favorites WHERE ?1 AND (html_content IS NOT NULL OR content_type IN ('image', 'video', 'file'))",
        ))?;
        let count_attachments = attachments.symlink_metadata().is_ok_and(|metadata| metadata.is_dir());
        let mut rows = stmt.query([count_attachments])?;
        let mut counted = HashSet::new();
        while bytes <= max_bytes {
            let Some(row) = rows.next()? else { break };
            bytes += row.get::<_, u64>(3)?;
            if bytes > max_bytes {
                break;
            }
            if !count_attachments {
                continue;
            }
            let content = row.get_ref(0)?.as_str().map_err(|error| error.to_string())?;
            let html = row.get_ref(1)?.as_str_or_null().map_err(|error| error.to_string())?;
            let paths = self.collect_attachment_paths_for_cleanup(content, html, row.get(2)?, attachments);
            // An unreadable row still contributes its stored byte length.
            let Ok(paths) = paths else { continue };
            for path in paths {
                if !counted.insert(path.clone()) {
                    continue;
                }
                match path.symlink_metadata() {
                    Ok(metadata) if metadata.is_file() => bytes += metadata.len(),
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(bytes)
    }
    pub fn toggle_pin_with_conn(
        &self,
        conn: &Connection,
        id: i64,
        is_pinned: bool,
    ) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        if is_pinned {
            // Set pinned_order to max + 1 so it appears at top
            conn.execute(
                "UPDATE clipboard_history 
                 SET is_pinned = 1, 
                     pinned_order = (SELECT COALESCE(MAX(pinned_order), 0) + 1 FROM clipboard_history WHERE is_pinned = 1),
                     timestamp = ?2,
                     sort_at = ?2
                 WHERE id = ?1",
                params![id, now],
            ).map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE clipboard_history SET is_pinned = 0, pinned_order = 0, timestamp = ?2, sort_at = ?2 WHERE id = ?1",
                params![id, now],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn update_pinned_order_with_conn(
        &self,
        conn: &Connection,
        orders: Vec<(i64, i64)>,
    ) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        for (id, order) in orders {
            conn.execute(
                "UPDATE clipboard_history SET pinned_order = ?, timestamp = ?, sort_at = ? WHERE id = ?",
                params![order, now, now, id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn get_entry_by_id_with_conn(
        &self,
        conn: &Connection,
        id: i64,
    ) -> Result<Option<ClipboardEntry>, String> {
        self.get_entry_with_decoder(conn, id, encryption::decrypt_stored_value, false)
    }

    pub(crate) fn get_entry_read_only(
        &self,
        conn: &Connection,
        id: i64,
        decryption: &encryption::ReadOnlyDecryption,
    ) -> Result<Option<ClipboardEntry>, String> {
        self.get_entry_with_decoder(conn, id, |value| decryption.decrypt(value), true)
    }

    fn get_entry_with_decoder(
        &self,
        conn: &Connection,
        id: i64,
        decrypt: impl Fn(&str) -> Result<String, String>,
        strict_tags: bool,
    ) -> Result<Option<ClipboardEntry>, String> {
        let mut stmt = conn.prepare(
            "SELECT id, content_type, content, html_content, source_app, sort_at, preview, is_pinned, tags, use_count, is_external, pinned_order, source_app_path, note, created_at, last_used_at, sort_at, image_width, image_height
             FROM clipboard_history 
             WHERE id = ? 
             LIMIT 1",
        ).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let tags = if strict_tags {
                let raw: Option<String> = row.get(8).map_err(|error| error.to_string())?;
                raw.as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default()
            } else {
                let raw: String = row.get(8).unwrap_or_else(|_| "[]".to_string());
                serde_json::from_str(&raw).unwrap_or_default()
            };

            let content_raw: String = row.get(2).map_err(|e| e.to_string())?;
            let html_raw: Option<String> = row.get(3).map_err(|e| e.to_string())?;
            let preview_raw: String = row.get(6).map_err(|e| e.to_string())?;
            let content = decrypt(&content_raw)?;
            let preview = decrypt(&preview_raw)?;
            let html_content = html_raw.as_deref().map(decrypt).transpose()?;

            Ok(Some(ClipboardEntry {
                id: row.get(0).map_err(|e| e.to_string())?,
                content_type: row.get(1).map_err(|e| e.to_string())?,
                content,
                html_content,
                source_app: row.get(4).map_err(|e| e.to_string())?,
                timestamp: row.get(5).map_err(|e| e.to_string())?,
                created_at: row.get(14).unwrap_or_else(|_| row.get(5).unwrap_or(0)),
                last_used_at: row.get(15).unwrap_or(0),
                sort_at: row.get(16).unwrap_or_else(|_| row.get(5).unwrap_or(0)),
                preview,
                is_pinned: row.get::<_, i32>(7).map_err(|e| e.to_string())? == 1,
                tags,
                use_count: row.get(9).unwrap_or(0),
                is_external: row.get::<_, i32>(10).unwrap_or(0) == 1,
                pinned_order: row.get(11).unwrap_or(0),
                source_app_path: row.get(12).unwrap_or(None),
                note: row.get::<_, String>(13).unwrap_or_default(),
                ocr_text: None,
                image_width: row.get(17).map_err(|e| e.to_string())?,
                image_height: row.get(18).map_err(|e| e.to_string())?,
                ocr_match: false,
                file_preview_exists: true,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn update_entry_content_with_conn(
        &self,
        conn: &Connection,
        id: i64,
        content: &str,
        preview: &str,
        data_dir: Option<&std::path::Path>,
    ) -> Result<(), String> {
        if conn.is_autocommit() {
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            self.update_entry_content_with_conn(&tx, id, content, preview, data_dir)?;
            return tx.commit().map_err(|e| e.to_string());
        }
        self.validate_entry_with_conn(conn, id)?;
        let (old_content_raw, content_type, tags_json, has_html) = conn
            .query_row(
                "SELECT content, content_type, tags, (html_content IS NOT NULL) FROM clipboard_history WHERE id = ?",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .map_err(|e| e.to_string())?;

        let old_content = self.maybe_decrypt_text(&old_content_raw)?;
        // Procceed if content changed, OR if content is same but we need to transition away from rich text/clear HTML
        if old_content == content && content_type != "rich_text" && !has_html {
            return Ok(());
        }

        self.queue_replaced_attachments(conn, id, data_dir, content, None)?;
        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
        let should_encrypt = has_sensitive_tag(&tags);

        if is_text_type(&content_type) {
            let hash = calc_text_hash(content) as i64;
            let new_type = if content_type == "rich_text" {
                "text"
            } else {
                &content_type
            };
            if should_encrypt {
                let encrypted_content = self.maybe_encrypt_text(content)?;
                let encrypted_preview = self.maybe_encrypt_text(preview)?;
                conn.execute(
                    "UPDATE clipboard_history SET content = ?, preview = ?, content_hash = ?, html_content = NULL, content_type = ? WHERE id = ?",
                    params![encrypted_content, encrypted_preview, hash, new_type, id],
                ).map_err(|e| e.to_string())?;
            } else {
                conn.execute(
                    "UPDATE clipboard_history SET content = ?, preview = ?, content_hash = ?, html_content = NULL, content_type = ? WHERE id = ?",
                    params![encryption::encode_plain_for_storage(content), encryption::encode_plain_for_storage(preview), hash, new_type, id],
                ).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        let (content_value, preview_value) = if should_encrypt {
            (
                self.maybe_encrypt_text(content)?,
                self.maybe_encrypt_text(preview)?,
            )
        } else {
            (
                encryption::encode_plain_for_storage(content),
                encryption::encode_plain_for_storage(preview),
            )
        };
        let image_hash = (content_type == "image").then(|| calc_image_hash(content).unwrap_or(0));
        conn.execute(
            "UPDATE clipboard_history SET content = ?1, preview = ?2, html_content = NULL,
                content_hash = COALESCE(?3, content_hash),
                ocr_text = CASE WHEN ?3 IS NOT NULL THEN NULL ELSE ocr_text END,
                image_width = CASE WHEN ?3 IS NOT NULL THEN NULL ELSE image_width END,
                image_height = CASE WHEN ?3 IS NOT NULL THEN NULL ELSE image_height END,
                is_external = COALESCE(?4, is_external) WHERE id = ?5",
            params![
                content_value,
                preview_value,
                image_hash,
                image_hash.map(|_| std::path::Path::new(content).is_absolute()),
                id
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_entry_content_if_current(
        &self, id: i64, created_at: i64, content: &str, preview: &str,
        data_dir: Option<&std::path::Path>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Ok(Self::mutate_if_current(&conn, EntryIdentity { id, created_at }, |tx| {
            self.update_entry_content_with_conn(tx, id, content, preview, data_dir)
        })?.is_some())
    }

    pub(crate) fn mutate_if_current<T>(
        conn: &Connection,
        entry: EntryIdentity,
        mutate: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        if !Self::entry_has_created_at(&tx, entry.id, entry.created_at)? {
            return Ok(None);
        }
        let result = mutate(&tx)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Some(result))
    }

    fn entry_has_created_at(conn: &Connection, id: i64, created_at: i64) -> Result<bool, String> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard_history WHERE id = ? AND created_at = ?)",
            params![id, created_at],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
    }

    pub fn set_ocr_text_if_current(&self, id: i64, created_at: i64, text: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE clipboard_history SET ocr_text = ?1 WHERE id = ?2 AND created_at = ?3 AND content_type = 'image'",
            params![text, id, created_at],
        ).map(|changed| changed > 0).map_err(|e| e.to_string())
    }

    pub fn get_entry_content_full_with_conn(
        &self,
        conn: &Connection,
        id: i64,
    ) -> Result<Option<(String, String)>, String> {
        let mut stmt = conn
            .prepare("SELECT content, content_type FROM clipboard_history WHERE id = ?")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let content: String = row.get(0).map_err(|e| e.to_string())?;
            let content_type: String = row.get(1).map_err(|e| e.to_string())?;
            Ok(Some((self.maybe_decrypt_text(&content)?, content_type)))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn get_entry_content_at(&self, id: i64, created_at: Option<i64>) -> Result<Option<String>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        let stored = conn.query_row(
            "SELECT content FROM clipboard_history WHERE id = ?1 AND (?2 IS NULL OR created_at = ?2)",
            params![id, created_at],
            |row| row.get::<_, String>(0),
        ).optional().map_err(|e| e.to_string())?;
        stored.map(|content| self.maybe_decrypt_text(&content)).transpose()
    }

    pub fn get_entry_content_with_html_with_conn(
        &self,
        conn: &Connection,
        id: i64,
    ) -> Result<Option<(String, String, Option<String>, i64)>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT content, content_type, html_content, created_at FROM clipboard_history WHERE id = ?",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let content: String = row.get(0).map_err(|e| e.to_string())?;
            let content_type: String = row.get(1).map_err(|e| e.to_string())?;
            let html_raw: Option<String> = row.get(2).map_err(|e| e.to_string())?;
            let html_content = html_raw.map(|v| self.maybe_decrypt_text(&v)).transpose()?;
            Ok(Some((
                self.maybe_decrypt_text(&content)?,
                content_type,
                html_content,
                row.get(3).map_err(|e| e.to_string())?,
            )))
        } else {
            Ok(None)
        }
    }
}

impl ClipboardRepository for SqliteClipboardRepository {
    fn save(
        &self,
        entry: &ClipboardEntry,
        data_dir: Option<&std::path::Path>,
    ) -> Result<i64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.save_with_conn(&conn, entry, data_dir, None)
    }

    fn get_history(
        &self,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.load_history(None, limit, offset, content_type, ClipboardSortMode::Manual)
    }

    fn get_history_sorted(
        &self,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
        sort_mode: ClipboardSortMode,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.load_history(None, limit, offset, content_type, sort_mode)
    }

    fn get_history_since(
        &self,
        since_timestamp: i64,
        limit: i32,
        offset: i32,
        content_type: Option<&str>,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.load_history(
            Some(since_timestamp),
            limit,
            offset,
            content_type,
            ClipboardSortMode::Manual,
        )
    }

    fn search(
        &self,
        query: &str,
        limit: i32,
        tag_only: bool,
        note_only: bool,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.search_filtered(query, limit, tag_only, note_only, None)
    }

    fn delete(&self, id: i64, data_dir: Option<&std::path::Path>) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.delete_with_conn(&conn, id, data_dir)
    }

    fn clear(&self, data_dir: Option<&std::path::Path>) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        // Get IDs of unpinned items without tags.
        let ids = {
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM clipboard_history
             WHERE is_pinned = 0
               AND NOT EXISTS (SELECT 1 FROM entry_tags WHERE entry_id = clipboard_history.id)",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<rusqlite::Result<Vec<i64>>>().map_err(|e| e.to_string())?
        };

        // Keep per-entry cleanup, but commit it as one transaction.
        // The previous implementation performed one durable SQLite commit per
        // entry and then VACUUMed synchronously, freezing the app on large lists.
        self.delete_entries(&conn, &ids, data_dir, now_ms())
    }

    fn get_count(&self) -> Result<i64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT COUNT(*) FROM clipboard_history")
            .map_err(|e| e.to_string())?;
        let count: i64 = stmt
            .query_row([], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count)
    }

    fn increment_use_count(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE clipboard_history
             SET use_count = use_count + 1, last_used_at = ?1
             WHERE id = ?2",
            params![now_ms(), id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn touch_entry(&self, id: i64, timestamp: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn.execute(
            "UPDATE clipboard_history SET timestamp = ?1, sort_at = ?1 WHERE id = ?2",
            params![timestamp, id],
        )
        .map_err(|e| e.to_string())?;
        if updated == 0 { Err("Entry not found".into()) } else { Ok(()) }
    }

    fn toggle_pin(&self, id: i64, is_pinned: bool) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.toggle_pin_with_conn(&conn, id, is_pinned)
    }

    fn update_pinned_order(&self, orders: Vec<(i64, i64)>) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        self.update_pinned_order_with_conn(&tx, orders)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn get_entry_by_id(&self, id: i64) -> Result<Option<ClipboardEntry>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.get_entry_by_id_with_conn(&conn, id)
    }

    fn get_entry_by_content(
        &self,
        content: &str,
        content_type: Option<&str>,
    ) -> Result<Option<i64>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.find_by_content_with_conn(&conn, content, content_type)
    }

    fn update_entry_content(&self, id: i64, content: &str, preview: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.update_entry_content_with_conn(&conn, id, content, preview, None)
    }

    fn update_entry_note(&self, id: i64, note: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        self.validate_entry_with_conn(&conn, id)?;
        let cleaned = note.trim();
        conn.execute(
            "UPDATE clipboard_history SET note = ?1 WHERE id = ?2",
            params![cleaned, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn get_entry_content(&self, id: i64) -> Result<Option<String>, String> {
        self.get_entry_content_at(id, None)
    }

    fn get_entry_content_full(&self, id: i64) -> Result<Option<(String, String)>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.get_entry_content_full_with_conn(&conn, id)
    }

    fn get_ocr_text(&self, id: i64) -> Result<Option<String>, String> {
        let conn = self.reader.lock().unwrap();
        self.get_ocr_text_with_conn(&conn, id)
    }

    fn get_entry_content_with_html(
        &self,
        id: i64,
    ) -> Result<Option<(String, String, Option<String>, i64)>, String> {
        let conn = self.reader.lock().map_err(|e| e.to_string())?;
        self.get_entry_content_with_html_with_conn(&conn, id)
    }
}

#[cfg(test)]
mod tests;
