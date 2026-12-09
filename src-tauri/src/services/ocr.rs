//! Text in copied images (粘贴为文字, and search), with Apple's Vision
//! framework: offline, free, reads Simplified / Traditional Chinese and
//! English. The approach follows Maccy (MIT, © Alex Rodionov): recognize in
//! the background when the image is copied and keep the result with the entry.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{LazyLock, Mutex, OnceLock};
use tokio::sync::oneshot;

use base64::Engine;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};
use tauri::{AppHandle, Emitter, Manager};

use crate::app_state::{AppDataDir, SessionHistory};
use crate::database::DbState;
use crate::domain::models::{ClipboardEntry, EntryIdentity, EntryVersion};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::clipboard_repo::ClipboardRepository;
use crate::services::content_handler::FileVersion;

/// Larger files aren't screenshots of text, and tie up the worker.
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const LANGUAGES: [&str; 3] = ["zh-Hans", "zh-Hant", "en-US"];

/// Recognizes the text in encoded image bytes (PNG, JPEG, HEIC, first GIF frame).
pub fn recognize_text(bytes: &[u8]) -> Result<String, String> {
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        let options = NSDictionary::<VNImageOption, AnyObject>::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );

        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        let languages: Vec<Retained<NSString>> = LANGUAGES
            .iter()
            .map(|tag| NSString::from_str(tag))
            .collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
        request.setAutomaticallyDetectsLanguage(true);

        let base: Retained<VNRequest> = Retained::into_super(Retained::into_super(request.clone()));
        handler
            .performRequests_error(&NSArray::from_retained_slice(&[base]))
            .map_err(|error| error.localizedDescription().to_string())?;

        let Some(observations) = request.results() else {
            return Ok(String::new());
        };
        let lines: Vec<String> = observations
            .iter()
            .filter_map(|observation| observation.topCandidates(1).firstObject())
            .map(|candidate| candidate.string().to_string())
            .collect();
        Ok(lines.join("\n"))
    })
}

fn image_bytes(
    content: &str,
    data_dir: &Path,
    expected_file: Option<FileVersion>,
) -> AppResult<(Vec<u8>, Option<(PathBuf, FileVersion)>)> {
    use std::io::Read;
    let too_large = || AppError::Validation("ocr_image_too_large".into());
    if let Some((_, encoded)) = content
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(','))
    {
        if encoded.len() as u64 > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
            return Err(too_large());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| AppError::Validation("ocr_invalid_image".into()))?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err(too_large());
        }
        return Ok((bytes, None));
    }
    let missing = || AppError::Validation("file_missing".into());
    let path = crate::database::resolve_entry_file_path(content, data_dir).ok_or_else(missing)?;
    let version = FileVersion::read(&path).ok_or_else(missing)?;
    if expected_file.is_some_and(|expected| expected != version) {
        return Err(AppError::Validation("content_unavailable".into()));
    }
    if version.len > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    Ok((bytes, Some((path, version))))
}

fn store_result(
    app: &AppHandle,
    version: &EntryVersion,
    file: Option<(PathBuf, FileVersion)>,
    text: &str,
) -> Result<bool, String> {
    let file_matches = || {
        file.as_ref()
            .is_none_or(|(path, version)| FileVersion::read(path) == Some(*version))
    };
    let saved = if version.id > 0 {
        let db = app.state::<DbState>();
        let conn = db.conn.lock().unwrap();
        file_matches() && db.repo.store_ocr_for_version(&conn, version, text)?
    } else {
        let session = app.state::<SessionHistory>();
        let mut items = session.0.write().unwrap();
        if let Some(item) = items
            .iter_mut()
            .find(|item| version.matches(item) && file_matches())
        {
            item.ocr_text = Some(text.to_string());
            true
        } else {
            false
        }
    };
    if saved {
        let _ = app.emit("clipboard-ocr-ready", version.id);
    }
    Ok(saved)
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct OcrJob {
    version: EntryVersion,
    data_dir: PathBuf,
    file_version: Option<FileVersion>,
}

impl OcrJob {
    fn new(version: EntryVersion, data_dir: PathBuf) -> Self {
        let file_version = if version.content.starts_with("data:") {
            None
        } else {
            crate::database::resolve_entry_file_path(&version.content, &data_dir)
                .and_then(|path| FileVersion::read(&path))
        };
        Self {
            version,
            data_dir,
            file_version,
        }
    }
}

type OcrReply = oneshot::Sender<AppResult<String>>;
static OCR_QUEUE: OnceLock<SyncSender<OcrJob>> = OnceLock::new();
static PENDING: LazyLock<Mutex<HashMap<OcrJob, Vec<OcrReply>>>> = LazyLock::new(Default::default);

fn recognize_entry(app: &AppHandle, job: &OcrJob) -> AppResult<String> {
    if let Some(text) = cached_text_for_version(
        &app.state::<DbState>(),
        &app.state::<SessionHistory>(),
        &job.version,
    )? {
        return Ok(text);
    }
    let (bytes, file) = image_bytes(&job.version.content, &job.data_dir, job.file_version)?;
    let text = recognize_text(&bytes).map_err(AppError::Internal)?;
    if !store_result(app, &job.version, file, &text)? {
        return Err(AppError::Validation("content_unavailable".into()));
    }
    Ok(text)
}

fn cached_text_for_version(
    state: &DbState,
    session: &SessionHistory,
    expected: &EntryVersion,
) -> AppResult<Option<String>> {
    let (stored, current) = current_entry(state, session, expected.id)?;
    if current.as_ref() != Some(expected) {
        return Err(AppError::Validation("content_unavailable".into()));
    }
    Ok(stored)
}

fn queue(app: &AppHandle) -> &'static SyncSender<OcrJob> {
    OCR_QUEUE.get_or_init(|| {
        let (sender, receiver) = sync_channel::<OcrJob>(16);
        let app = app.clone();
        std::thread::spawn(move || {
            for job in receiver {
                let result = recognize_entry(&app, &job);
                let replies = PENDING.lock().unwrap().remove(&job).unwrap();
                for reply in replies {
                    let _ = reply.send(result.clone());
                }
            }
        });
        sender
    })
}

fn schedule(
    sender: &SyncSender<OcrJob>,
    pending: &mut HashMap<OcrJob, Vec<OcrReply>>,
    job: OcrJob,
    reply: Option<OcrReply>,
) -> AppResult<()> {
    if let Some(replies) = pending.get_mut(&job) {
        replies.extend(reply);
        return Ok(());
    }
    sender.try_send(job.clone()).map_err(|error| match error {
        TrySendError::Full(_) => AppError::Validation("ocr_busy".into()),
        TrySendError::Disconnected(_) => AppError::Internal("ocr_unavailable".into()),
    })?;
    pending.insert(job, reply.into_iter().collect());
    Ok(())
}

pub fn enqueue(app: &AppHandle, entry: &ClipboardEntry) {
    if entry.id == 0 || entry.ocr_text.is_some() {
        return;
    }
    if entry.id > 0
        && matches!(
            app.state::<DbState>().repo.get_ocr_text(entry.id),
            Ok(Some(_))
        )
    {
        return;
    }
    let data_dir = app.state::<AppDataDir>().0.lock().unwrap().clone();
    let job = OcrJob::new(EntryVersion::from_entry(entry), data_dir);
    if let Err(error) = schedule(queue(app), &mut PENDING.lock().unwrap(), job, None) {
        crate::info!("Skipping background OCR: {error}");
    }
}

fn current_entry(
    state: &DbState,
    session: &SessionHistory,
    id: i64,
) -> AppResult<(Option<String>, Option<EntryVersion>)> {
    if id > 0 {
        return crate::infrastructure::encryption::read_with_key(|| {
            let mut conn = state.repo.reader.lock().unwrap();
            // The text and the entry version must describe the same committed row.
            let tx = conn.transaction()?;
            let entry = state.repo.get_entry_by_id_with_conn(&tx, id)?;
            let stored = state.repo.get_ocr_text_with_conn(&tx, id)?;
            tx.commit()?;
            Ok((stored, entry.as_ref().map(EntryVersion::from_entry)))
        });
    }
    let items = session.0.read().unwrap();
    let item = items.iter().find(|item| item.id == id);
    Ok((
        item.and_then(|item| item.ocr_text.clone()),
        item.map(EntryVersion::from_entry),
    ))
}

pub async fn text_for_entry(
    app: &AppHandle,
    id: i64,
    created_at: Option<i64>,
) -> AppResult<(String, EntryIdentity)> {
    let (reply, received) = oneshot::channel();
    let app = app.clone();
    let identity = tauri::async_runtime::spawn_blocking(move || -> AppResult<EntryIdentity> {
        let (stored, version) = current_entry(&app.state::<DbState>(), &app.state::<SessionHistory>(), id)?;
        let version = version
            .filter(|version| created_at.is_none_or(|expected| version.identity().created_at == expected))
            .ok_or_else(|| AppError::Validation("content_unavailable".into()))?;
        let identity = version.identity();
        if let Some(text) = stored {
            let _ = reply.send(Ok(text));
        } else {
            let data_dir = app.state::<AppDataDir>().0.lock().unwrap().clone();
            let job = OcrJob::new(version, data_dir);
            schedule(queue(&app), &mut PENDING.lock().unwrap(), job, Some(reply))?;
        }
        Ok(identity)
    }).await.map_err(|e| AppError::Internal(e.to_string()))??;
    let text = received
        .await
        .map_err(|_| AppError::Internal("ocr_unavailable".into()))??;
    Ok((text, identity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_image_and_missing_file_have_distinct_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.png");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();
        let read = || image_bytes(path.to_str().unwrap(), dir.path(), None);
        assert!(matches!(read(), Err(AppError::Validation(code)) if code == "ocr_image_too_large"));
        std::fs::remove_file(path.as_path()).unwrap();
        assert!(matches!(read(), Err(AppError::Validation(code)) if code == "file_missing"));
    }

    #[test]
    fn queued_ocr_joins_manual_requests_and_rejects_stale_entries() {
        use crate::infrastructure::repository::{
            clipboard_repo::SqliteClipboardRepository, settings_repo::SqliteSettingsRepository,
            tag_repo::SqliteTagRepository,
        };
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("clipboard.db");
        let conn = Arc::new(Mutex::new(crate::database::init_db(path.to_str().unwrap()).unwrap()));
        let state = DbState {
            repo: SqliteClipboardRepository::with_reader(conn.clone(), &path).unwrap(),
            settings_repo: SqliteSettingsRepository::new(conn.clone()),
            tag_repo: SqliteTagRepository::new(conn.clone()),
            conn,
        };
        let session = SessionHistory(Default::default());
        let photo = root.path().join("scan.png");
        image::RgbImage::new(8, 8).save(&photo).unwrap();
        state
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO clipboard_history
            (id, content_type, content, source_app, timestamp, created_at, preview)
            VALUES (1, 'image', ?, 'Finder', 1, 1, '')",
                [photo.to_str().unwrap()],
            )
            .unwrap();
        let (_, version) = current_entry(&state, &session, 1).unwrap();
        let version = version.unwrap();
        state.conn.lock().unwrap().execute_batch(
            "BEGIN; UPDATE clipboard_history SET ocr_text='uncommitted' WHERE id=1",
        ).unwrap();
        let before_commit = current_entry(&state, &session, 1).unwrap().0;
        state.conn.lock().unwrap().execute_batch("ROLLBACK").unwrap();
        assert_eq!(before_commit, None);
        let job = || OcrJob::new(version.clone(), root.path().into());
        let (sender, receiver) = sync_channel(1);
        let mut pending = HashMap::new();
        schedule(&sender, &mut pending, job(), None).unwrap();
        let (reply, _received) = oneshot::channel();
        schedule(&sender, &mut pending, job(), Some(reply)).unwrap();
        assert_eq!(pending[&job()].len(), 1);
        assert!(cached_text_for_version(&state, &session, &version)
            .unwrap()
            .is_none());
        state
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE clipboard_history SET content = 'changed' WHERE id = 1",
                [],
            )
            .unwrap();
        let (_, changed) = current_entry(&state, &session, 1).unwrap();
        let changed_job = OcrJob {
            version: changed.unwrap(),
            ..job()
        };
        assert!(
            matches!(schedule(&sender, &mut pending, changed_job, None), Err(AppError::Validation(code)) if code == "ocr_busy")
        );
        let queued = receiver.try_recv().unwrap();
        assert!(receiver.try_recv().is_err());
        image::RgbImage::new(24, 24).save(&photo).unwrap();
        assert!(
            matches!(image_bytes(&version.content, root.path(), queued.file_version), Err(AppError::Validation(code)) if code == "content_unavailable")
        );
        assert!(cached_text_for_version(&state, &session, &queued.version).is_err());
        state
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM clipboard_history", [])
            .unwrap();
        assert!(cached_text_for_version(&state, &session, &queued.version).is_err());
    }

    /// Set `OCR_TEST_IMAGE` to an image containing both Chinese and English text.
    /// Run `cargo test reads_chinese_and_english_from_an_image -- --ignored`.
    #[test]
    #[ignore]
    fn reads_chinese_and_english_from_an_image() {
        let path = std::env::var("OCR_TEST_IMAGE").expect("OCR_TEST_IMAGE");
        let text = super::recognize_text(&std::fs::read(path).unwrap()).unwrap();
        assert!(!text.trim().is_empty(), "OCR returned no text");
    }
}
