use crate::app_state::{AppDataDir, SessionHistory, SettingsState};
use crate::database::{
    attachment_extension, calc_image_hash, calc_text_hash, is_text_type, stable_bytes_hash,
    DbState, PendingAttachments,
};
use crate::domain::models::{ClipboardEntry, EntryIdentity, EntryVersion};
use crate::infrastructure::macos_api::clipboard::clipboard_file_references;
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use crate::services::clipboard::utils::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone)]
pub enum ClipboardData {
    Text(String),
    RichText { text: String, html: String, fallback: Option<(Vec<u8>, &'static str)>, rtf: Option<Vec<u8>> },
    Image { bytes: Vec<u8>, extension: String },
    Files(Vec<String>),
}

pub struct PipelineContext {
    pub data: ClipboardData,
    pub app_handle: AppHandle,
    pub source_app: String,
    pub source_app_path: Option<String>,
    pub timestamp: i64,
    observation: CaptureObservation,
    pub entry: Option<ClipboardEntry>,
    pub should_stop: bool,
    pub pending_removals: Vec<EntryIdentity>,
    pub encoded_image: Option<(Vec<u8>, String)>,
    content_hash: Option<i64>,
    persistent: bool,
    data_dir: PathBuf,
    pending_attachments: PendingAttachments,
    formats_cleared: bool,
}

impl PipelineContext {
    pub(super) fn new(
        app_handle: AppHandle,
        data: ClipboardData,
        source_app: String,
        source_app_path: Option<String>,
        timestamp: i64,
        observation: CaptureObservation,
        persistent: bool,
    ) -> Self {
        let data_dir = app_handle.state::<AppDataDir>().0.lock().unwrap().clone();
        Self {
            data,
            app_handle,
            source_app,
            source_app_path,
            timestamp,
            observation,
            entry: None,
            should_stop: false,
            pending_removals: Vec::new(),
            encoded_image: None,
            content_hash: None,
            persistent,
            data_dir,
            pending_attachments: PendingAttachments::default(),
            formats_cleared: false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct CaptureObservation {
    pub captured_at: Instant,
    // The history timestamp is clamped to keep it increasing across clock changes.
    pub wall_timestamp: i64,
    pub change_count_delta: isize,
    pub generation: u64,
    pub capsule_enabled: bool,
}

#[derive(Clone, Copy)]
struct NoticeCapture {
    identity: EntryIdentity,
    content_hash: Option<i64>,
    observation: CaptureObservation,
}

impl NoticeCapture {
    fn matches(self, earlier: Self) -> bool {
        self.observation.generation == earlier.observation.generation
            && self.identity == earlier.identity
            && self.content_hash == earlier.content_hash
    }

    fn within(self, earlier: Self, window_ms: u64) -> bool {
        let now = self.observation;
        let then = earlier.observation;
        now.generation == then.generation
            && now
                .captured_at
                .checked_duration_since(then.captured_at)
                .is_some_and(|elapsed| elapsed <= Duration::from_millis(window_ms))
            && now
                .wall_timestamp
                .checked_sub(then.wall_timestamp)
                .and_then(|elapsed| u64::try_from(elapsed).ok())
                .is_some_and(|elapsed| elapsed <= window_ms)
    }
}

#[derive(Default)]
struct CopyNoticeHistory {
    previous: Option<NoticeCapture>,
    before_previous: Option<NoticeCapture>,
    last_notified: Option<NoticeCapture>,
}

impl CopyNoticeHistory {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn should_notify(&mut self, capture: NoticeCapture, enabled: bool) -> bool {
        if !enabled || !capture.observation.capsule_enabled {
            self.clear();
            return false;
        }
        if self.previous.is_some_and(|previous| {
            previous.observation.generation != capture.observation.generation
        }) {
            self.clear();
        }

        let suppress = self.previous.is_some_and(|previous| {
            if capture.matches(previous) {
                capture.observation.change_count_delta >= 2
                    || self.last_notified.is_some_and(|notified| {
                        capture.matches(notified) && capture.within(notified, 5000)
                    })
            } else {
                self.before_previous.is_some_and(|before_previous| {
                    capture.matches(before_previous) && capture.within(previous, 1000)
                })
            }
        });

        self.before_previous = self.previous.replace(capture);
        if !suppress {
            self.last_notified = Some(capture);
        }
        !suppress
    }
}

pub trait PipelineStage {
    fn process(&self, context: &mut PipelineContext);
}

pub struct ClipboardPipeline {
    stages: Vec<Box<dyn PipelineStage + Send + Sync>>,
    copy_notices: CopyNoticeHistory,
}

impl ClipboardPipeline {
    pub fn new() -> Self {
        Self {
            stages: vec![
                Box::new(DiscoveryStage),
                Box::new(TransformationStage),
                Box::new(PersistenceStage),
            ],
            copy_notices: CopyNoticeHistory::default(),
        }
    }

    pub(super) fn reset_copy_notice_history(&mut self) {
        self.copy_notices.clear();
    }

    pub fn execute(&mut self, context: &mut PipelineContext) {
        let attachments = crate::database::ATTACHMENT_WRITERS.read().unwrap();
        for stage in &self.stages {
            stage.process(context);
            if context.should_stop {
                self.reset_copy_notice_history();
                return;
            }
        }
        // Distribution can wait for a paste that is cleaning up attachments.
        drop(attachments);
        DistributionStage.process(context, &mut self.copy_notices);
    }
}

// Stage 1: Discovery
pub struct DiscoveryStage;
impl PipelineStage for DiscoveryStage {
    fn process(&self, ctx: &mut PipelineContext) {
        let (content_type, content, html_content) = match &mut ctx.data {
            ClipboardData::Text(t) => (detect_content_type(t), t.clone(), None),
            ClipboardData::RichText { text, html, .. } => {
                let line_plain = normalize_clipboard_line_endings(text);
                let content = if looks_like_cf_html_header_text(&line_plain)
                    || (line_plain.is_empty() && !html.trim().is_empty())
                    || looks_like_html_fragment(&line_plain)
                {
                    derive_rich_text_content(text, Some(html))
                } else {
                    line_plain
                };
                ("rich_text".to_string(), content, Some(html.clone()))
            }
            ClipboardData::Image { bytes, extension } => {
                ctx.encoded_image = Some((std::mem::take(bytes), std::mem::take(extension)));
                ("image".to_string(), String::new(), None)
            }
            ClipboardData::Files(f) => {
                let content = f.join("\n");
                if f.len() == 1 {
                    let path = &f[0];
                    let lower = path.to_lowercase();
                    if super::has_image_extension(std::path::Path::new(path)) {
                        ("image".to_string(), path.clone(), None)
                    } else if lower.ends_with(".mp4")
                        || lower.ends_with(".mkv")
                        || lower.ends_with(".avi")
                        || lower.ends_with(".mov")
                        || lower.ends_with(".wmv")
                        || lower.ends_with(".flv")
                        || lower.ends_with(".webm")
                    {
                        ("video".to_string(), path.clone(), None)
                    } else {
                        ("file".to_string(), content, None)
                    }
                } else {
                    ("file".to_string(), content, None)
                }
            }
        };

        let preview = build_entry_preview(&content_type, &content, html_content.as_deref());

        let is_external =
            (content_type == "file" || content_type == "video" || content_type == "image")
                && !content.starts_with("data:");

        ctx.entry = Some(ClipboardEntry {
            id: 0,
            content_type,
            content,
            html_content,
            source_app: ctx.source_app.clone(),
            source_app_path: ctx.source_app_path.as_deref()
                .map(|path| crate::infrastructure::app_path::normalize_app_path(path).into_owned()),
            timestamp: ctx.timestamp,
            created_at: ctx.timestamp,
            last_used_at: 0,
            sort_at: ctx.timestamp,
            preview,
            is_pinned: false,
            tags: Vec::new(),
            note: String::new(),
            ocr_text: None,
            ocr_match: false,
            session_copied_at: (!ctx.persistent).then_some(ctx.timestamp),
            matched_copy: None,
            match_excerpt: None,
            use_count: 0,
            is_external,
            pinned_order: 0,
            file_preview_exists: true,
            image_width: None,
            image_height: None,
        });
    }
}

// Stage 2: Transformation
pub struct TransformationStage;
fn clean_capture(entry: &mut ClipboardEntry, app: &str, path: Option<&str>, cleanup: &CaptureCleanup) -> Option<bool> {
    let mut changed = false;
    let apply = |entry: &mut ClipboardEntry, rules: &[(regex::Regex, CleanupAction)]| {
        if rules.is_empty() || !is_text_type(&entry.content_type) {
            return Some(false);
        }
        let text = apply_cleanup_rules(&entry.content, rules)?;
        if text.trim().is_empty() || text == "__IGNORE_CAPTURE__" {
            return None;
        }
        Some(apply_cleaned_text(entry, text))
    };
    for (policy, rules) in cleanup.apps.iter() {
        if app_cleanup_policy_matches(policy, app, path, &entry.content_type) {
            if policy.action.eq_ignore_ascii_case("ignore") {
                return None;
            }
            changed |= apply(entry, rules)?;
        }
    }
    changed |= apply(entry, &cleanup.global)?;
    Some(changed)
}

impl PipelineStage for TransformationStage {
    fn process(&self, ctx: &mut PipelineContext) {
        let entry = ctx.entry.as_mut().unwrap();
        let settings = ctx.app_handle.state::<SettingsState>();

        // Normalize line endings only; preserve leading/trailing whitespace (#97).
        entry.content = entry.content.replace("\r\n", "\n");

        // App policies first: an image from an app set to "ignore" must not be
        // written to disk at all (it used to be saved, then dropped, and left).
        let cleanup = settings.cleanup.lock().unwrap().clone();
        let Some(changed) = clean_capture(entry, &ctx.source_app, ctx.source_app_path.as_deref(), &cleanup) else {
            ctx.should_stop = true;
            return;
        };
        ctx.formats_cleared |= changed;

        // Session-only mode keeps images out of the permanent attachments folder:
        // they live under session/ for this run only (see session_storage_root).
        let storage_root = if ctx.persistent {
            ctx.data_dir.clone()
        } else {
            session_storage_root(&ctx.data_dir)
        };
        if entry.content_type == "image" {
            let Some(hash) = capture_image_with_dimensions(
                entry, ctx.encoded_image.take(), &storage_root, &mut ctx.pending_attachments,
            ) else {
                eprintln!(">>> [CLIPBOARD] Could not save captured image");
                ctx.should_stop = true;
                return;
            };
            ctx.content_hash = Some(hash);
        } else {
            ctx.content_hash = Some(calc_text_hash(&entry.content) as i64);
        }
        if let Some(html) = &entry.html_content {
            let Some(html) = prepare_capture_html(html, &storage_root, ctx.persistent,
                &mut ctx.pending_attachments, &mut ctx.data) else {
                crate::error!("Could not save rich text image attachment");
                ctx.should_stop = true;
                return;
            };
            entry.html_content = Some(html);
        }
    }
}

fn capture_image_with_dimensions(
    entry: &mut ClipboardEntry, encoded: Option<(Vec<u8>, String)>,
    root: &std::path::Path, pending: &mut PendingAttachments,
) -> Option<i64> {
    let hash = capture_image(entry, encoded, root, pending)?;
    if let Ok((width, height)) = crate::app::commands::thumbnail_cmd::image_dimensions(
        std::path::Path::new(&entry.content),
    ) {
        entry.image_width = Some(width);
        entry.image_height = Some(height);
    }
    Some(hash)
}

pub(super) fn prepare_capture_html(
    html: &str, root: &std::path::Path, persistent: bool,
    pending: &mut PendingAttachments, data: &mut ClipboardData,
) -> Option<String> {
    let mut html = if persistent {
        let html = process_local_images_in_html(html, root, pending);
        externalize_rich_image_fallback(&html, root, pending)
    } else {
        embed_local_images(html)
    };
    if let ClipboardData::RichText { fallback, rtf, .. } = data {
        if let Some((bytes, extension)) = fallback.take() {
            let payload = if persistent {
                let path = pending.write(&root.join("attachments"), &bytes, extension, stable_bytes_hash(&bytes))?;
                path.to_string_lossy().into_owned()
            } else {
                use base64::Engine;
                let mime = if extension == "jpg" { "jpeg" } else { extension };
                format!("data:image/{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
            };
            html = attach_rich_image_fallback(&html, &payload);
        }
        if let Some(data) = rtf.take() {
            let format = crate::domain::models::NamedClipboardFormat { name: "Rich Text Format".into(), data };
            html = attach_rich_named_formats(&html, &[format]);
        }
    }
    Some(html)
}

fn apply_cleaned_text(entry: &mut ClipboardEntry, cleaned: String) -> bool {
    let cleaned = cleaned.replace("\r\n", "\n");
    if cleaned == entry.content {
        return false;
    }
    entry.content = cleaned;
    if entry.content_type == "rich_text" {
        entry.content_type = detect_content_type(&entry.content);
    }
    entry.html_content = None;
    entry.preview = build_entry_preview(&entry.content_type, &entry.content, None);
    true
}

fn capture_image(
    entry: &mut ClipboardEntry,
    encoded: Option<(Vec<u8>, String)>,
    root: &std::path::Path,
    pending: &mut PendingAttachments,
) -> Option<i64> {
    let attachments = root.join("attachments");
    let (bytes, extension) = match encoded {
        Some(image) => image,
        None => {
            let path = std::path::Path::new(&entry.content);
            let metadata = std::fs::metadata(path).ok()?;
            if !metadata.is_file() || metadata.len() == 0 {
                return None;
            }
            if crate::database::managed_attachment(path, &attachments) {
                pending.protect(path);
                return calc_image_hash(&entry.content);
            }
            let (backup, hash) = crate::database::copy_named_image(path, &attachments, Some(pending))?;
            entry.content = backup.to_str()?.to_owned();
            entry.is_external = true;
            return Some(hash);
        }
    };
    let hash = stable_bytes_hash(&bytes);
    let extension = attachment_extension(&bytes, &extension);
    entry.content = pending
        .write(&attachments, &bytes, extension, hash)?
        .to_str()?
        .to_string();
    entry.is_external = true;
    Some(hash as i64)
}
fn duplicate_content_matches(content: &str, kind: &str, html: Option<&str>, old: &str, old_kind: &str, old_html: Option<&str>) -> bool {
    let compatible = kind == old_kind || (is_text_type(kind) && is_text_type(old_kind));
    if !compatible || normalize_clipboard_line_endings(content) != normalize_clipboard_line_endings(old) {
        return false;
    }
    if kind == "rich_text" && old_kind == "rich_text" {
        return match (html, old_html) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                normalize_clipboard_line_endings(&html_with_original_image_sources(a))
                    == normalize_clipboard_line_endings(&html_with_original_image_sources(b))
            }
            _ => false,
        };
    }
    true
}

fn preserve_rich_format(entry: &mut ClipboardEntry, existing: &ClipboardEntry) {
    if entry.content_type != "rich_text" && existing.content_type == "rich_text" {
        entry.content_type = existing.content_type.clone();
        entry.html_content = existing.html_content.clone();
    } else if existing
        .html_content
        .as_deref()
        .is_some_and(|html| html.contains("<!--DEWCLIP_REMOTE_SRC:"))
        && entry.html_content.as_deref().is_some_and(has_remote_images)
    {
        entry.html_content = existing.html_content.clone();
    }
}

fn matches_capture(
    incoming: &ClipboardEntry,
    existing: &ClipboardEntry,
    formats_cleared: bool,
) -> bool {
    !(formats_cleared && existing.content_type == "rich_text")
        && duplicate_content_matches(
            &incoming.content,
            &incoming.content_type,
            incoming.html_content.as_deref(),
            &existing.content,
            &existing.content_type,
            existing.html_content.as_deref(),
        )
}

fn deduplicate_persistent(
    db: &DbState,
    conn: &rusqlite::Connection,
    entry: &mut ClipboardEntry,
    hash: Option<i64>,
    formats_cleared: bool,
) {
    let existing = if is_text_type(&entry.content_type) {
        db.repo
            .find_text_capture_candidates(conn, &entry.content, hash.unwrap())
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|id| db.repo.get_entry_by_id_with_conn(conn, id).ok().flatten())
            .find(|existing| matches_capture(entry, existing, formats_cleared))
    } else {
        let id = if entry.content_type == "image" {
            db.repo
                .find_image_capture_candidate(conn, &entry.content, hash)
        } else {
            db.repo
                .find_by_content_with_conn(conn, &entry.content, Some(&entry.content_type))
        };
        id.ok()
            .flatten()
            .and_then(|id| db.repo.get_entry_by_id_with_conn(conn, id).ok().flatten())
    };
    if let Some(existing) = existing {
        preserve_entry_metadata(entry, existing);
    }
}

fn preserve_entry_metadata(entry: &mut ClipboardEntry, existing: ClipboardEntry) {
    preserve_rich_format(entry, &existing);
    entry.id = existing.id;
    entry.created_at = existing.created_at;
    entry.last_used_at = existing.last_used_at;
    entry.is_pinned = existing.is_pinned;
    entry.pinned_order = existing.pinned_order;
    entry.note = existing.note;
    entry.ocr_text = existing.ocr_text;
    entry.use_count = existing.use_count + 1;
    for tag in existing.tags {
        if !entry.tags.contains(&tag) {
            entry.tags.push(tag);
        }
    }
}

// Stage 4: Persistence. Matching and updating a duplicate share one lock.
pub struct PersistenceStage;
impl PipelineStage for PersistenceStage {
    fn process(&self, ctx: &mut PipelineContext) {
        let entry = ctx.entry.as_mut().unwrap();
        if ctx.persistent {
            if crate::database::has_sensitive_tag(&entry.tags) && !cfg!(feature = "portable") {
                crate::infrastructure::encryption::prepare_storage_key();
            }
            let db = ctx.app_handle.state::<DbState>();
            let conn = db.conn.lock().unwrap();
            deduplicate_persistent(&db, &conn, entry, ctx.content_hash, ctx.formats_cleared);
            match db
                .repo
                .save_with_conn(&conn, entry, Some(&ctx.data_dir), ctx.content_hash)
            {
                Ok(id) => entry.id = id,
                Err(error) => {
                    eprintln!(">>> [CLIPBOARD] Could not save capture: {error}");
                    ctx.should_stop = true;
                    return;
                }
            }
            ctx.pending_attachments = PendingAttachments::default();
            drop(conn);
            let session = ctx.app_handle.state::<SessionHistory>();
            session.0.write().unwrap().retain(|item| {
                let duplicate = matches_capture(entry, item, ctx.formats_cleared);
                if duplicate {
                    ctx.pending_removals.push(EntryIdentity::from_entry(item));
                }
                !duplicate
            });
        } else {
            let session = ctx.app_handle.state::<SessionHistory>();
            let mut session = session.0.write().unwrap();
            if let Some(index) = session
                .iter()
                .rposition(|item| matches_capture(entry, item, ctx.formats_cleared))
            {
                let existing = session[index].clone();
                let id = existing.id;
                preserve_entry_metadata(entry, existing);
                session[index] = entry.clone();
                session.retain(|item| {
                    let duplicate =
                        item.id != id && matches_capture(entry, item, ctx.formats_cleared);
                    if duplicate {
                        ctx.pending_removals.push(EntryIdentity::from_entry(item));
                    }
                    !duplicate
                });
                return;
            }
            static NEXT_SESSION_ID: std::sync::atomic::AtomicI64 =
                std::sync::atomic::AtomicI64::new(-1);
            entry.id = NEXT_SESSION_ID.fetch_sub(1, Ordering::Relaxed);
            session.push_back(entry.clone());
            if session.len() > 500 {
                if let Some(removed) = session.pop_front() {
                    ctx.pending_removals.push(EntryIdentity::from_entry(&removed));
                }
            }
        }
    }
}

// Stage 7: Distribution
struct DistributionStage;
impl DistributionStage {
    fn process(&self, ctx: &mut PipelineContext, copy_notices: &mut CopyNoticeHistory) {
        let entry = ctx.entry.as_ref().unwrap();
        crate::app::commands::history_cmd::publish_capture(entry, &ctx.data_dir, &ctx.pending_removals,
            |identity| { let _ = ctx.app_handle.emit("clipboard-removed", identity); },
            |listed| { let _ = ctx.app_handle.emit("clipboard-updated", listed); });
        if crate::services::paste_queue::on_captured(
            &ctx.app_handle,
            entry,
            ctx.observation.captured_at,
            &ctx.pending_removals,
        ) {
            copy_notices.clear();
        } else {
            let enabled = ctx
                .app_handle
                .state::<SettingsState>()
                .capsule_enabled
                .load(Ordering::Relaxed);
            let capture = NoticeCapture {
                identity: EntryIdentity::from_entry(entry),
                content_hash: ctx.content_hash,
                observation: ctx.observation,
            };
            if copy_notices.should_notify(capture, enabled) {
                crate::app::capsule::notify_copied(&ctx.app_handle, entry);
            }
        }

        if entry.content_type == "image" {
            crate::app::commands::thumbnail_cmd::pre_generate_image_thumbnail(&ctx.app_handle, entry);
            crate::services::ocr::enqueue(&ctx.app_handle, entry);
        }

        if entry.is_external
            && !std::path::Path::new(&entry.content).starts_with(&ctx.data_dir.join("attachments"))
            && !std::path::Path::new(&entry.content)
                .starts_with(session_storage_root(&ctx.data_dir))
        {
            if let Some(path) =
                crate::services::content_handler::existing_file_path_from_content(&entry.content)
            {
                crate::services::content_handler::register_file_preview_watch(
                    ctx.app_handle.clone(),
                    entry,
                    path,
                    true,
                );
            }
        }
        queue_remote_images(
            &ctx.app_handle,
            entry,
            ctx.persistent.then(|| ctx.data_dir.clone()),
        );
        if ctx.persistent {
            crate::services::storage_manager::after_capture(&ctx.app_handle, entry);
        }
    }
}

struct RemoteImagesJob {
    app: AppHandle,
    version: EntryVersion,
    html: String,
    root: Option<PathBuf>,
    max_bytes: usize,
}

fn queue_remote_images(app: &AppHandle, entry: &ClipboardEntry, root: Option<PathBuf>) {
    use std::sync::{mpsc, Arc, Mutex, OnceLock};
    static QUEUE: OnceLock<mpsc::SyncSender<RemoteImagesJob>> = OnceLock::new();

    let settings = app.state::<SettingsState>();
    if !settings.download_remote_images.load(Ordering::Relaxed) {
        return;
    }
    let Some(html) = entry
        .html_content
        .as_ref()
        .filter(|html| has_remote_images(html))
    else {
        return;
    };
    let sender = QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<RemoteImagesJob>(16);
        let receiver = Arc::new(Mutex::new(receiver));
        for _ in 0..2 {
            let receiver = receiver.clone();
            std::thread::spawn(move || loop {
                let job = receiver.lock().unwrap().recv();
                match job {
                    Ok(job) => complete_remote_images(job),
                    Err(_) => break,
                }
            });
        }
        sender
    });
    // Saturation keeps the original HTML and must never delay clipboard capture.
    let _ = sender.try_send(RemoteImagesJob {
        app: app.clone(),
        version: EntryVersion::from_entry(entry),
        html: html.clone(),
        root,
        max_bytes: settings.remote_image_max_bytes.load(Ordering::Relaxed) as usize,
    });
}

fn complete_remote_images(job: RemoteImagesJob) {
    let settings = job.app.state::<SettingsState>();
    if !settings.download_remote_images.load(Ordering::Relaxed) {
        return;
    }
    let mut pending = PendingAttachments::default();
    let html = localize_remote_images(
        &job.html, job.root.as_deref(), &mut pending, job.max_bytes, &settings.download_remote_images,
    );
    let changed = html != job.html && html.len() <= super::MAX_PIPELINE_HTML_BYTES;
    if job.version.id > 0 {
        if !changed && pending.paths().is_empty() {
            return;
        }
        let db = job.app.state::<DbState>();
        let conn = db.conn.lock().unwrap();
        let stored = if changed {
            db.repo.store_capture_html(&conn, &job.version, &job.html, html, job.root.as_deref())
        } else {
            Ok(None)
        };
        // A row can be deleted or edited while its downloads are running. The
        // sweep checks which downloaded files still have an owner.
        if let Err(error) = crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository::queue_attachment_deletions(
            &conn, pending.paths(), 0,
        ) {
            crate::error!(">>> [ATTACHMENTS] {error}");
        }
        match stored {
            Ok(Some(entry)) => {
                let _ = job
                    .app
                    .emit("clipboard-updated", truncate_entry_for_ui(entry));
                drop(conn);
                crate::services::storage_manager::after_attachments(&job.app);
            }
            Ok(None) => {}
            Err(error) => eprintln!(">>> [CLIPBOARD] Could not update copied HTML: {error}"),
        }
    } else if changed {
        let session = job.app.state::<SessionHistory>();
        let mut session = session.0.write().unwrap();
        if let Some(entry) = session.iter_mut().find(|entry| {
            job.version.matches(entry) && entry.html_content.as_deref() == Some(&job.html)
        }) {
            entry.html_content = Some(html);
            let _ = job
                .app
                .emit("clipboard-updated", truncate_entry_for_ui(entry.clone()));
        }
    }
}

use crate::app::data_directory::{owns_session, session_storage_root};

fn sweep_session_attachments(
    repo: &SqliteClipboardRepository,
    data_dir: &Path,
    session: Option<&SessionHistory>,
    clipboard_files: impl FnOnce() -> Option<Vec<String>>,
) -> crate::error::AppResult<()> {
    use std::os::unix::fs::MetadataExt;

    let root = session_storage_root(data_dir);
    let candidates = {
        let history = session.map(|history| history.0.read().unwrap());
        repo.unreferenced_session_files(&root, history.as_deref())?
    };
    if candidates.is_empty() {
        return Ok(());
    }
    // 不持有历史或数据库锁读取剪贴板。按文件身份比较，兼容路径别名和硬链接。
    let Some(files) = clipboard_files() else { return Ok(()) };
    let mut referenced = std::collections::HashSet::new();
    for file in files {
        let meta = match std::fs::metadata(file) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Ok(()),
        };
        referenced.insert((meta.dev(), meta.ino()));
    }
    let attachments = root.join("attachments");
    if !owns_session(&root) || !attachments.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Ok(());
    }
    for path in candidates {
        if !crate::database::managed_attachment(&path, &attachments) {
            continue;
        }
        let meta = path.symlink_metadata()?;
        if meta.is_file() && !referenced.contains(&(meta.dev(), meta.ino())) {
            SqliteClipboardRepository::remove_attachment_file(&path)?;
        }
    }
    Ok(())
}

fn wait_for_attachment_writers<'a>(
    writers: &'a std::sync::RwLock<()>,
    root: &Path,
    timeout: Duration,
) -> Option<std::sync::RwLockWriteGuard<'a, ()>> {
    let deadline = Instant::now() + timeout;
    loop {
        // 下载或编辑图片的线程可能已经释放写入锁，仍在提交文件引用。
        match writers.try_write() {
            Ok(guard) if !crate::database::media_writes_pending(root) => return Some(guard),
            Ok(_) | Err(std::sync::TryLockError::WouldBlock) => {}
            Err(std::sync::TryLockError::Poisoned(_)) => return None,
        }
        let remaining = deadline.checked_duration_since(Instant::now())?;
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

pub(crate) fn end_session_files(app: &AppHandle) {
    crate::database::stop_attachment_writes();
    let Some(data_dir) = crate::services::content_handler::app_data_dir(app) else { return };
    let Some(db) = app.try_state::<DbState>() else { return };
    let Some(_guard) = wait_for_attachment_writers(
        &crate::database::ATTACHMENT_WRITERS, &session_storage_root(&data_dir), Duration::from_secs(1),
    ) else {
        crate::error!(">>> [ATTACHMENTS] Cannot confirm attachment writes have finished, skipping cleanup");
        return;
    };
    if let Err(error) = sweep_session_attachments(&db.repo, &data_dir, None, clipboard_file_references) {
        crate::error!(">>> [ATTACHMENTS] {error}");
    }
}

pub(crate) fn sweep_files(app: &tauri::AppHandle, reconcile: bool) -> bool {
    crate::app::commands::thumbnail_cmd::sweep_session_previews(app, false);
    let Ok(_attachments) = crate::database::ATTACHMENT_WRITERS.try_write() else {
        return false;
    };
    let data_dir = app.state::<AppDataDir>().0.lock().unwrap().clone();
    let session = app.state::<SessionHistory>();
    let db = app.state::<DbState>();
    let persistent = (|| {
        let session = session.0.read().unwrap();
        let conn = db.conn.lock().unwrap();
        let candidates = if reconcile {
            db.repo.disk_reconciliation_candidates(&conn, &data_dir)?
        } else {
            Vec::new()
        };
        db.repo.sweep_attachment_deletions(&conn, &data_dir, candidates, session.iter())
    })();
    if let Err(error) = &persistent {
        crate::error!(">>> [ATTACHMENTS] {error}");
    }
    if let Err(error) = sweep_session_attachments(&db.repo, &data_dir, Some(&session), clipboard_file_references) {
        crate::error!(">>> [ATTACHMENTS] {error}");
        return false;
    }
    persistent.is_ok()
}

pub fn start_session_file_sweeper(app: tauri::AppHandle) {
    crate::services::storage_manager::start_sweeper(app);
}

#[cfg(test)]
mod session_file_tests;

#[cfg(test)]
mod copy_notice_tests {
    use super::*;

    fn capture_at(start: Instant, elapsed_ms: u64) -> NoticeCapture {
        NoticeCapture {
            identity: EntryIdentity {
                id: 7,
                created_at: 42,
            },
            content_hash: Some(88),
            observation: CaptureObservation {
                captured_at: start + Duration::from_millis(elapsed_ms),
                wall_timestamp: elapsed_ms as i64,
                change_count_delta: 1,
                generation: 0,
                capsule_enabled: true,
            },
        }
    }

    #[test]
    fn identical_content_after_unseen_writes_has_no_time_limit() {
        let start = Instant::now();
        for (delta, should_notify) in [(1, true), (2, false), (3, false)] {
            let mut history = CopyNoticeHistory::default();
            let first = capture_at(start, 0);
            let mut repeated = capture_at(start, 300_000);
            repeated.observation.change_count_delta = delta;
            assert!(history.should_notify(first, true));
            assert_eq!(history.should_notify(repeated, true), should_notify);
        }
    }

    #[test]
    fn repeat_window_starts_from_the_last_notice_for_either_kind_of_entry_id() {
        let start = Instant::now();
        for id in [7, -7] {
            let mut history = CopyNoticeHistory::default();
            let capture = |elapsed_ms| {
                let mut capture = capture_at(start, elapsed_ms);
                capture.identity.id = id;
                capture
            };
            assert!(history.should_notify(capture(0), true));
            assert!(!history.should_notify(capture(4000), true));
            assert!(!history.should_notify(capture(5000), true));
            assert!(history.should_notify(capture(5001), true));
            assert!(!history.should_notify(capture(5002), true));
        }
    }

    #[test]
    fn restore_window_starts_from_the_intervening_capture() {
        let start = Instant::now();
        for (gap, should_notify) in [(1000, false), (1001, true)] {
            let mut history = CopyNoticeHistory::default();
            let first = capture_at(start, 0);
            let mut intervening = capture_at(start, 60_000);
            intervening.identity.id += 1;
            let restored = capture_at(start, 60_000 + gap);
            assert!(history.should_notify(first, true));
            assert!(history.should_notify(intervening, true));
            assert_eq!(history.should_notify(restored, true), should_notify);
            if !should_notify {
                assert_eq!(history.last_notified.unwrap().identity, intervening.identity);
            }
        }
    }

    #[test]
    fn repeat_notifies_if_either_clock_is_outside_the_window() {
        let start = Instant::now();
        let first = capture_at(start, 100);
        for (monotonic_ms, wall_ms) in [(5101, 5100), (5100, 5101), (101, 99)] {
            let mut history = CopyNoticeHistory::default();
            let mut repeated = capture_at(start, monotonic_ms);
            repeated.observation.wall_timestamp = wall_ms;
            assert!(history.should_notify(first, true));
            assert!(history.should_notify(repeated, true));
        }
    }

    #[test]
    fn restore_notifies_if_either_clock_is_outside_the_window() {
        let start = Instant::now();
        let first = capture_at(start, 0);
        let mut intervening = capture_at(start, 200);
        intervening.identity.id += 1;
        for (monotonic_ms, wall_ms) in [(1201, 1200), (1200, 1201), (201, 199)] {
            let mut history = CopyNoticeHistory::default();
            let mut restored = capture_at(start, monotonic_ms);
            restored.observation.wall_timestamp = wall_ms;
            assert!(history.should_notify(first, true));
            assert!(history.should_notify(intervening, true));
            assert!(history.should_notify(restored, true));
        }
    }

    #[test]
    fn another_entry_reused_id_and_edited_body_each_get_a_notice() {
        let start = Instant::now();
        let first = capture_at(start, 0);
        let mut next = capture_at(start, 100);
        next.observation.change_count_delta = 2;
        let mut different_id = next;
        different_id.identity.id += 1;
        let mut reused_id = next;
        reused_id.identity.created_at += 1;
        let mut edited_body = next;
        edited_body.content_hash = Some(89);
        for changed in [different_id, reused_id, edited_body] {
            let mut history = CopyNoticeHistory::default();
            assert!(history.should_notify(first, true));
            assert!(history.should_notify(changed, true));
        }
    }

    #[test]
    fn interruption_breaks_repeat_even_when_change_count_jumps() {
        let start = Instant::now();
        let mut history = CopyNoticeHistory::default();
        let mut repeated = capture_at(start, 100);
        repeated.observation.generation += 1;
        repeated.observation.change_count_delta = 2;
        assert!(history.should_notify(capture_at(start, 0), true));
        assert!(history.should_notify(repeated, true));
    }

    #[test]
    fn interruption_breaks_restore_on_either_side_of_the_intervening_capture() {
        let start = Instant::now();
        for intervening_generation in [0, 1] {
            let mut history = CopyNoticeHistory::default();
            let mut intervening = capture_at(start, 50);
            intervening.identity.id += 1;
            intervening.observation.generation = intervening_generation;
            let mut restored = capture_at(start, 100);
            restored.observation.generation = 1;
            assert!(history.should_notify(capture_at(start, 0), true));
            assert!(history.should_notify(intervening, true));
            assert!(history.should_notify(restored, true));
        }
    }

    #[test]
    fn clearing_history_discards_both_captures_and_the_notice() {
        let start = Instant::now();
        let mut history = CopyNoticeHistory::default();
        let mut intervening = capture_at(start, 50);
        intervening.identity.id += 1;
        assert!(history.should_notify(capture_at(start, 0), true));
        assert!(history.should_notify(intervening, true));
        history.clear();
        assert!(history.previous.is_none());
        assert!(history.before_previous.is_none());
        assert!(history.last_notified.is_none());
        assert!(history.should_notify(capture_at(start, 100), true));
        history.clear();
        assert!(history.should_notify(capture_at(start, 200), true));
    }

    #[test]
    fn captures_with_notices_disabled_do_not_affect_notices_after_enabling() {
        let start = Instant::now();
        for (enabled_when_captured, enabled_when_distributed) in [(true, false), (false, true)] {
            let mut history = CopyNoticeHistory::default();
            let mut disabled_capture = capture_at(start, 50);
            disabled_capture.observation.capsule_enabled = enabled_when_captured;
            assert!(history.should_notify(capture_at(start, 0), true));
            assert!(!history.should_notify(disabled_capture, enabled_when_distributed));
            assert!(history.should_notify(capture_at(start, 100), true));
        }
    }
}

#[cfg(test)]
mod dedup_tests {
    use super::*;

    #[test]
    fn copying_after_undo_updates_the_restored_entry_with_its_metadata() {
        use crate::infrastructure::repository::{
            clipboard_repo::{deletion::{delete_history, undo_deletion}, SqliteClipboardRepository},
            settings_repo::SqliteSettingsRepository,
            tag_repo::SqliteTagRepository,
        };
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clipboard.db");
        let conn = Arc::new(Mutex::new(crate::database::init_db(path.to_str().unwrap()).unwrap()));
        let state = DbState {
            repo: SqliteClipboardRepository::with_reader(conn.clone(), &path).unwrap(),
            settings_repo: SqliteSettingsRepository::new(conn.clone()),
            tag_repo: SqliteTagRepository::new(conn.clone()),
            conn,
        };
        let conn = state.conn.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO clipboard_history(content_type,content,html_content,source_app,timestamp,created_at,
                 sort_at,preview,use_count,note)
             VALUES('rich_text','copy','<b>copy</b>','Notes',10,10,10,'copy',2,'remember');",
        ).unwrap();
        let mut copy = state.repo.get_entry_by_id_with_conn(&conn, 1).unwrap().unwrap();
        copy.id = 0;
        copy.created_at = 20;
        copy.timestamp = 20;
        copy.sort_at = 20;
        copy.note.clear();
        let mut session = Default::default();
        delete_history(&conn, &mut session, None).unwrap().unwrap();
        let restored = undo_deletion(&state.repo, &conn, &mut session, None).unwrap();
        let hash = calc_text_hash(&copy.content) as i64;
        deduplicate_persistent(&state, &conn, &mut copy, Some(hash), false);
        assert_eq!(EntryIdentity::from_entry(&copy), restored.identities[0]);
        let saved = state.repo.save_with_conn(&conn, &copy, Some(dir.path()), Some(hash)).unwrap();
        let entry = state.repo.get_entry_by_id_with_conn(&conn, saved).unwrap().unwrap();
        assert_eq!((entry.id, entry.created_at, entry.use_count), (1, 10, 3));
        assert_eq!(entry.note, "remember");
        assert_eq!(entry.html_content, copy.html_content);
    }

    #[test]
    fn finder_backup_keeps_its_filename_after_original_is_removed() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let source = root.join("旅行 照片%20\n原图.png");
        image::DynamicImage::new_rgb8(12, 8).save(&source).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let mut entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": 0, "content_type": "image", "content": source, "source_app": "Finder",
            "timestamp": 1, "preview": "", "is_pinned": false
        })).unwrap();
        let mut pending = PendingAttachments::default();
        capture_image_with_dimensions(&mut entry, None, &root, &mut pending).unwrap();
        std::fs::remove_file(&source).unwrap();
        let backup = std::path::Path::new(&entry.content);
        assert_eq!(backup.file_name(), source.file_name());
        assert_eq!(std::fs::read(backup).unwrap(), bytes);
        crate::services::clipboard_ops::check_payload_files(&entry.content, "image").unwrap();
        assert_eq!((entry.image_width, entry.image_height), (Some(12), Some(8)));
        assert_eq!(pending.paths(), [backup]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compiled_app_rules_run_before_global_rules_and_filter_images_before_capture() {
        let mut cleanup = CaptureCleanup::default();
        cleanup.set_apps(r#"[{"appName":"Notes","cleanupRules":"private => local"},{"appName":"Preview","action":"ignore"}]"#);
        cleanup.set_global("local => public");
        let snapshot = cleanup.clone();
        let mut entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": 1, "content_type": "rich_text", "content": "private", "source_app": "Notes",
            "timestamp": 1, "preview": "private", "is_pinned": false, "html_content": "<b>private</b>"
        })).unwrap();
        assert_eq!(clean_capture(&mut entry, "Notes", None, &snapshot), Some(true));
        assert_eq!(entry.content, "public");
        assert!(entry.html_content.is_none());
        cleanup.set_global("local => revised");
        assert!(std::sync::Arc::ptr_eq(&cleanup.apps, &snapshot.apps));
        entry.content = "private".into();
        assert_eq!(clean_capture(&mut entry, "Notes", None, &cleanup), Some(true));
        assert_eq!(entry.content, "revised");
        entry.content_type = "image".into();
        assert_eq!(clean_capture(&mut entry, "Preview", None, &cleanup), None);
        assert_eq!(clean_capture(&mut entry, "Notes", None, &cleanup), Some(false));
    }

    #[test]
    fn cleaned_text_does_not_reuse_html_or_native_formats() {
        let mut entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": 4, "content_type": "rich_text", "content": "public secret", "source_app": "test",
            "timestamp": 1, "preview": "public secret", "is_pinned": false, "html_content": "<b>public secret</b>"
        })).unwrap();
        let old = entry.clone();
        assert!(apply_cleaned_text(&mut entry, "public".into()));
        assert!(entry.html_content.is_none());
        assert_eq!(entry.preview, "public");
        assert_eq!(entry.content_type, "text");
        let mut unrelated_rich = old;
        unrelated_rich.content = "public".into();
        assert!(!matches_capture(&entry, &unrelated_rich, true));
    }

    #[test]
    fn unavailable_attachment_directory_stops_image_capture() {
        let root = std::env::temp_dir().join(format!("dewclip-capture-{}", uuid::Uuid::new_v4()));
        std::fs::write(&root, b"not a directory").unwrap();
        let mut entry: ClipboardEntry = serde_json::from_value(serde_json::json!({
            "id": 0, "content_type": "image", "content": "", "source_app": "test",
            "timestamp": 1, "preview": "", "is_pinned": false,
        }))
        .unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        assert!(capture_image(
            &mut entry,
            Some((bytes.into_inner(), "png".into())),
            &root,
            &mut PendingAttachments::default()
        )
        .is_none());
        assert_eq!(entry.id, 0);
        std::fs::remove_file(root).unwrap();
    }

    #[test]
    fn localized_html_still_deduplicates_against_its_source() {
        let raw = r#"<img src="https://example.org/image.png">"#;
        use base64::Engine;
        let original =
            base64::engine::general_purpose::STANDARD.encode("https://example.org/image.png");
        let localized =
            format!(r#"<img src="file:///tmp/img_1.png"><!--DEWCLIP_REMOTE_SRC:{original}-->"#);
        assert!(duplicate_content_matches(
            "caption",
            "rich_text",
            Some(raw),
            "caption",
            "rich_text",
            Some(&localized)
        ));
    }
    #[test]
    fn identical_text_merges_across_types_in_both_directions() {
        for a in ["text", "code", "url", "rich_text"] {
            for b in ["text", "code", "url", "rich_text"] {
                assert!(duplicate_content_matches("a\r\nb", a, Some("<b>a</b>"), "a\nb", b, Some("<b>a</b>")));
            }
        }
    }
    #[test]
    fn different_formats_and_meaningful_whitespace_stay_separate() {
        assert!(!duplicate_content_matches("a", "rich_text", Some("<b>a</b>"), "a", "rich_text", Some("<i>a</i>")));
        assert!(!duplicate_content_matches(" a", "text", None, "a", "text", None));
        assert!(!duplicate_content_matches("a", "file", None, "a", "text", None));
    }
    #[test]
    fn plain_recapture_preserves_existing_html() {
        let mut incoming = serde_json::from_value::<ClipboardEntry>(serde_json::json!({
            "id": 0, "content_type": "text", "content": "a", "source_app": "test", "timestamp": 1, "preview": "a", "is_pinned": false
        })).unwrap();
        incoming.content_type = "text".into();
        let mut existing = serde_json::from_value::<ClipboardEntry>(serde_json::json!({
            "id": 0, "content_type": "text", "content": "a", "source_app": "test", "timestamp": 1, "preview": "a", "is_pinned": false
        })).unwrap();
        existing.content_type = "rich_text".into();
        existing.html_content = Some("<b>a</b>".into());
        preserve_rich_format(&mut incoming, &existing);
        assert_eq!(incoming.content_type, "rich_text");
        assert_eq!(incoming.html_content, existing.html_content);
    }
}
