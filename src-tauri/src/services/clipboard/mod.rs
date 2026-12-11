mod pipeline;
pub(crate) use pipeline::sweep_files;
pub use pipeline::{start_session_file_sweeper, sweep_session_files};
mod utils;

use crate::app_state::SettingsState;
pub use crate::database::DbState;
#[cfg(target_os = "macos")]
use crate::global_state::{copy_notice_generation, interrupt_copy_notices};
#[cfg(target_os = "macos")]
use crate::infrastructure::macos_api::{clipboard as native, window::get_active_app_snapshot};

use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const MAX_CAPTURE_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_CAPTURE_IMAGE_PIXELS: usize = 60_000_000;

fn has_image_extension(path: &std::path::Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext|
        matches!(ext.to_ascii_lowercase().as_str(), "gif" | "png" | "jpg" | "jpeg" | "webp" | "bmp" | "heic" | "heif"))
}

fn single_image_file(paths: &[String]) -> Option<()> {
    use std::io::Read;
    let [path] = paths else { return None };
    if !has_image_extension(std::path::Path::new(path)) { return None; }
    if !std::fs::metadata(path).ok()?.is_file() { return None; }
    let file = std::fs::File::open(path).ok()?;
    let mut header = Vec::new();
    file.take(256).read_to_end(&mut header).ok()?;
    crate::database::image_extension_from_magic(&header).map(|_| ())
}

#[cfg(target_os = "macos")]
struct CaptureSnapshot {
    observation: pipeline::CaptureObservation,
    files: Option<Vec<String>>,
    text: Option<String>,
    html: Option<String>,
    rtf: Option<Vec<u8>>,
    image: Option<(Vec<u8>, &'static str)>,
    source_app: String,
    source_app_path: Option<String>,
    timestamp: i64,
    capture_files: bool,
    capture_rich_text: bool,
    persistent: bool,
}

#[cfg(target_os = "macos")]
impl CaptureSnapshot {
    fn read(app: &AppHandle, count: isize, previous_count: isize) -> Result<Option<Self>, ()> {
        let captured_at = std::time::Instant::now();
        if native::change_count() != count {
            return Err(());
        }
        if native::is_own_change(count) || native::is_clipboard_marked_private() {
            return if native::change_count() == count {
                interrupt_copy_notices();
                Ok(None)
            } else {
                Err(())
            };
        }

        let generation = copy_notice_generation();
        let settings = app.state::<SettingsState>();
        let active_app = get_active_app_snapshot();
        let capture_files = settings.capture_files.load(Ordering::Relaxed);
        let capture_rich_text = settings.capture_rich_text.load(Ordering::Relaxed);
        let persistent = settings.persistent.load(Ordering::Relaxed);
        let capsule_enabled = settings.capsule_enabled.load(Ordering::Relaxed);
        let files = native::get_clipboard_files();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let mut snapshot = Self {
            observation: pipeline::CaptureObservation {
                captured_at,
                wall_timestamp: timestamp,
                change_count_delta: count.saturating_sub(previous_count),
                generation,
                capsule_enabled,
            },
            files,
            text: None,
            html: None,
            rtf: None,
            image: None,
            source_app: active_app.app_name,
            source_app_path: active_app.process_path,
            timestamp,
            capture_files,
            capture_rich_text,
            persistent,
        };
        if snapshot.files.is_none() {
            snapshot.text =
                native::get_clipboard_text().filter(|s| s.len() <= MAX_PIPELINE_TEXT_BYTES);
            if capture_rich_text {
                snapshot.html =
                    native::get_clipboard_html().filter(|s| s.len() <= MAX_PIPELINE_HTML_BYTES);
                snapshot.rtf = native::get_clipboard_rtf(MAX_PIPELINE_TEXT_BYTES);
            }
            snapshot.image = native::get_clipboard_image_bytes(MAX_CAPTURE_IMAGE_BYTES);
        }
        if native::is_clipboard_marked_private() {
            return if native::change_count() == count {
                interrupt_copy_notices();
                Ok(None)
            } else {
                Err(())
            };
        }
        if native::change_count() != count {
            return Err(());
        }
        Ok(Some(snapshot))
    }

    fn into_data(&mut self) -> Option<ClipboardData> {
        if let Some(files) = self.files.take() {
            if self.capture_files {
                return Some(ClipboardData::Files(files));
            }
            single_image_file(&files)?;
            return Some(ClipboardData::Files(files));
        }

        let image = self.image.take().and_then(|(bytes, extension)| {
            if matches!(extension, "tiff" | "heic") {
                native::encode_clipboard_png(&bytes, MAX_CAPTURE_IMAGE_PIXELS)
                    .map(|png| (png, "png"))
            } else {
                Some((bytes, extension))
            }
        });
        let mut html = self.html.take();
        if html.as_ref().is_none_or(|html| html.trim().is_empty()) {
            if let Some(rtf) = &self.rtf {
                html = native::convert_rtf_to_html(rtf);
            }
        }
        let has_rich_html = html.as_ref().is_some_and(|html| {
            !html.trim().is_empty() && !(image.is_some() && utils::html_is_image_only(html))
        });
        if !has_rich_html {
            if let Some((bytes, extension)) = image {
                return Some(ClipboardData::Image {
                    bytes,
                    extension: extension.to_string(),
                });
            }
        }
        let payload = utils::resolve_clipboard_text_capture(
            self.text.as_deref(),
            html.as_deref(),
            None,
            self.capture_rich_text,
            &self.source_app,
            self.source_app_path.as_deref(),
        )?;
        let Some(html) = payload.html.filter(|html| !html.trim().is_empty()) else {
            return Some(ClipboardData::Text(payload.text));
        };

        Some(ClipboardData::RichText {
            text: payload.text,
            html,
            fallback: image,
            rtf: self.rtf.take(),
        })
    }
}

pub fn start_clipboard_monitor(app: AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let snapshot_app = app.clone();
        let mut last_timestamp = 0;
        let mut pipeline = ClipboardPipeline::new();
        crate::services::clipboard_listener::listen_clipboard(
            move |count, previous_count| {
                let mut snapshot = CaptureSnapshot::read(&snapshot_app, count, previous_count)?;
                if let Some(snapshot) = &mut snapshot {
                    snapshot.timestamp = snapshot.timestamp.max(last_timestamp + 1);
                    last_timestamp = snapshot.timestamp;
                }
                Ok(snapshot)
            },
            move |mut snapshot| {
                let Some(data) = snapshot.into_data().filter(payload_within_limits) else {
                    pipeline.reset_copy_notice_history();
                    return;
                };
                let mut context = PipelineContext::new(
                    app.clone(),
                    data,
                    snapshot.source_app,
                    snapshot.source_app_path,
                    snapshot.timestamp,
                    snapshot.observation,
                    snapshot.persistent,
                );
                pipeline.execute(&mut context);
            },
        );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}



pub use pipeline::{ClipboardData, ClipboardPipeline, PipelineContext};
pub(crate) use utils::{file_names, file_names_match, truncate_entry_for_ui};
pub use utils::{
    CaptureCleanup,
    app_likely_word_processor, attach_rich_image_fallback, attach_rich_named_formats,
    build_clipboard_text_fingerprint, build_entry_preview, build_exact_paste_html,
    derive_rich_text_content, detect_content_type, embed_local_images, encode_cf_html,
    entry_matches_search, extract_animated_image_data_url_from_html,
    extract_animated_image_data_url_from_text, extract_first_image_data_url_from_html,
    html_has_renderable_rich_body, normalize_clipboard_line_endings,
    normalize_plain_text_for_clipboard_paste, parse_cf_html, plain_text_from_tabular_html,
    plain_text_requires_exact_paste, repair_html_fragment, rich_paste_needs_exact_text,
    rtf_bytes_from_named_formats,
    sanitize_tabular_html_for_paste,
    split_rich_html_and_image_fallback,
    split_rich_html_and_named_formats, truncate_html_for_preview,
};

const MAX_PIPELINE_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIPELINE_HTML_BYTES: usize = 16 * 1024 * 1024;

fn payload_within_limits(data: &ClipboardData) -> bool {
    let within_limits = match data {
        ClipboardData::Text(text) => text.len() <= MAX_PIPELINE_TEXT_BYTES,
        ClipboardData::RichText { text, html, .. } => {
            text.len() <= MAX_PIPELINE_TEXT_BYTES && html.len() <= MAX_PIPELINE_HTML_BYTES
        }
        _ => true,
    };
    if !within_limits {
        eprintln!(
            ">>> [CLIPBOARD] Skip pipeline: payload exceeds text/html limits (text:{} bytes, html:{} bytes)",
            MAX_PIPELINE_TEXT_BYTES,
            MAX_PIPELINE_HTML_BYTES
        );
    }
    within_limits
}


#[cfg(test)]
mod capture_tests {
    use super::*;

    fn observation() -> pipeline::CaptureObservation {
        pipeline::CaptureObservation {
            captured_at: std::time::Instant::now(),
            wall_timestamp: 0,
            change_count_delta: 1,
            generation: 0,
            capsule_enabled: true,
        }
    }

    #[test]
    fn large_rtf_and_html_are_checked_independently_without_an_image() {
        let mut snapshot = CaptureSnapshot {
            observation: observation(), files: None, text: Some("Notes".into()),
            html: Some(format!("<b>Notes</b><!--{}-->", " ".repeat(3 * 1024 * 1024))),
            rtf: Some(format!("{{\\rtf1 {} }}", "A".repeat(MAX_PIPELINE_TEXT_BYTES - 16)).into_bytes()),
            image: None, source_app: "TextEdit".into(), source_app_path: None,
            timestamp: 0, capture_files: true, capture_rich_text: true, persistent: true,
        };
        let data = snapshot.into_data().unwrap();
        assert!(matches!(&data, ClipboardData::RichText { rtf: Some(_), .. }));
        assert!(payload_within_limits(&data));
    }

    #[test]
    fn rich_capture_accepts_large_png_and_rtf_representations() {
        let mut state = 1u32;
        let pixels = image::RgbImage::from_fn(2560, 2048, |_, _| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [r, g, b, _] = state.to_le_bytes();
            image::Rgb([r, g, b])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut snapshot = CaptureSnapshot {
            observation: observation(), files: None,
            text: Some("Slide notes".into()), html: Some("<b>Slide notes</b>".into()),
            rtf: Some(format!("{{\\rtf1 {} }}", "Slide notes ".repeat(500_000)).into_bytes()),
            image: Some((png.into_inner(), "png")), source_app: "Keynote".into(),
            source_app_path: None, timestamp: 0, capture_files: true, capture_rich_text: true, persistent: true,
        };
        let mut data = snapshot.into_data().unwrap();
        assert!(payload_within_limits(&data));
        let ClipboardData::RichText { html, fallback, rtf, .. } = &data else { panic!("expected rich text") };
        let html = html.clone();
        let png_size = fallback.as_ref().unwrap().0.len();
        assert!(png_size > 15 * 1024 * 1024);
        let rtf = rtf.clone().unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut pending = crate::database::PendingAttachments::default();
        let stored = pipeline::prepare_capture_html(&html, root.path(), true, &mut pending, &mut data).unwrap();
        let (stored, formats) = utils::split_rich_html_and_named_formats(&stored);
        assert_eq!(utils::rtf_bytes_from_named_formats(&formats).unwrap(), rtf);
        let (body, fallback) = utils::split_rich_html_and_image_fallback(&stored);
        assert_eq!(body, html);
        let backup = std::path::PathBuf::from(fallback.unwrap());
        assert_eq!(pending.paths(), [backup.as_path()]);
        assert_eq!(backup.metadata().unwrap().len(), png_size as u64);
    }
}
