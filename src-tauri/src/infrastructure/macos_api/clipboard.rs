#[cfg(target_os = "macos")]
use objc2::rc::{autoreleasepool, Retained};
#[cfg(target_os = "macos")]
use objc2::runtime::ProtocolObject;
#[cfg(target_os = "macos")]
use objc2::ClassType;
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeRTF,
    NSPasteboardTypeRTFD, NSPasteboardTypeString, NSPasteboardWriting,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

pub struct ImageData {
    pub width: usize,
    pub height: usize,
    pub bytes: Vec<u8>,
}

static SEQ: AtomicU32 = AtomicU32::new(1);
static LAST_SIG: OnceLock<Mutex<u64>> = OnceLock::new();
const CLIPBOARD_SIG_MAX_BYTES: usize = 32 * 1024;

fn compute_clipboard_signature() -> u64 {
    let mut hasher = DefaultHasher::new();

    #[cfg(target_os = "macos")]
    autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        // We only hash a small part of the string for signature if it's text.
        // For performance, we prefer checking the change count first if available,
        // but for deduplication we still need a signature.
        if let Some(text) = unsafe { pb.stringForType(NSPasteboardTypeString) } {
            let s = text.to_string();
            let len = s.len().min(CLIPBOARD_SIG_MAX_BYTES);
            s[..len].hash(&mut hasher);
        } else if let Some(html) = unsafe { pb.stringForType(NSPasteboardTypeHTML) } {
            let s = html.to_string();
            let len = s.len().min(CLIPBOARD_SIG_MAX_BYTES);
            s[..len].hash(&mut hasher);
        } else if unsafe { pb.dataForType(NSPasteboardTypeRTF).is_some() } {
            "__RTF__".hash(&mut hasher);
        } else if unsafe { pb.dataForType(NSPasteboardTypeRTFD).is_some() } {
            "__RTFD__".hash(&mut hasher);
        } else {
            // Check for image types too
            if unsafe { pb.dataForType(NSPasteboardTypePNG).is_some() } {
                "__IMAGE_PNG__".hash(&mut hasher);
            }
        }
    });

    hasher.finish()
}

/// changeCount of the latest write made by the app.
static OWN_CHANGE_COUNT: Mutex<Option<isize>> = Mutex::new(None);

fn clear_for_own_write(pb: &NSPasteboard) {
    let mut own_count = OWN_CHANGE_COUNT.lock().unwrap();
    *own_count = Some(pb.clearContents());
    crate::global_state::interrupt_copy_notices();
}

/// NSPasteboard's change counter (bumped on every write by any app).
pub fn change_count() -> isize {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount() as isize);

}

/// Whether this observed change came from one of our native writers.
pub fn is_own_change(count: isize) -> bool {
    *OWN_CHANGE_COUNT.lock().unwrap() == Some(count)
}

/// Every item on the pasteboard with all its types as raw data, so it can be
/// put back exactly (images, rich text and files included).
pub struct PasteboardSnapshot {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    items: Vec<Vec<(String, Vec<u8>)>>,
}

/// None when the content is larger than `max_bytes` in total.
pub fn snapshot_pasteboard(max_bytes: usize) -> Option<PasteboardSnapshot> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| snapshot_from(&NSPasteboard::generalPasteboard(), max_bytes));
}

#[cfg(target_os = "macos")]
fn snapshot_from(pb: &NSPasteboard, max_bytes: usize) -> Option<PasteboardSnapshot> {
    let change_count = pb.changeCount();
    let items = pb.pasteboardItems();
    let snapshot = snapshot_items(items.iter().flat_map(|items| items.iter()), max_bytes)?;
    (pb.changeCount() == change_count).then_some(snapshot)
}

#[cfg(target_os = "macos")]
fn snapshot_items(
    pasteboard_items: impl IntoIterator<Item = Retained<NSPasteboardItem>>,
    max_bytes: usize,
) -> Option<PasteboardSnapshot> {
    let mut total = 0usize;
    let mut items = Vec::new();
    for item in pasteboard_items {
        let mut entries = Vec::new();
        for pasteboard_type in item.types().iter() {
            if let Some(data) = item.dataForType(&pasteboard_type) {
                total += data.len();
                if total > max_bytes {
                    return None;
                }
                entries.push((pasteboard_type.to_string(), data.to_vec()));
            }
        }
        items.push(entries);
    }
    Some(PasteboardSnapshot { items })
}

/// Put a snapshot back. The write is marked as the app's own, so it is not
/// recorded as a new copy.
pub fn restore_pasteboard(snapshot: &PasteboardSnapshot) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        // Mark the write as ours before the data goes in: the listener can see
        // the new change count while large snapshots are still being copied.
        clear_for_own_write(&pb);
        let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
            snapshot_to_items(snapshot).into_iter().map(ProtocolObject::from_retained).collect();
        if objects.is_empty() || pb.writeObjects(&NSArray::from_retained_slice(&objects)) {
            Ok(())
        } else {
            Err("Failed to restore the clipboard".to_string())
        }
    });
}

#[cfg(target_os = "macos")]
fn snapshot_to_items(snapshot: &PasteboardSnapshot) -> Vec<Retained<NSPasteboardItem>> {
    snapshot.items.iter().map(|entries| {
        let item = NSPasteboardItem::new();
        for (pasteboard_type, data) in entries {
            item.setData_forType(&NSData::with_bytes(data), &NSString::from_str(pasteboard_type));
        }
        item
    }).collect()
}

#[cfg(all(test, target_os = "macos"))]
mod pasteboard_snapshot_tests {
    use super::*;

    #[test]
    fn native_snapshot_round_trip_preserves_multiple_formats_and_items() {
        autoreleasepool(|_| {
            let text = NSPasteboardItem::new();
            let file = NSPasteboardItem::new();
            let expected = [
                [
                    ("public.utf8-plain-text", "Original text"),
                    ("public.html", "<strong>Original text</strong>"),
                ].as_slice(),
                [("public.file-url", "file:///private/tmp/attachment.txt")].as_slice(),
            ];
            for (item, formats) in [&text, &file].into_iter().zip(expected) {
                for (kind, value) in formats {
                    assert!(item.setData_forType(&NSData::with_bytes(value.as_bytes()), &NSString::from_str(kind)));
                }
            }
            let snapshot = snapshot_items([text, file], 1024).unwrap();
            let restored = snapshot_to_items(&snapshot);
            assert_eq!(restored.len(), expected.len());
            for (item, formats) in restored.iter().zip(expected) {
                assert_eq!(item.types().count(), formats.len());
                for (kind, value) in formats {
                    assert_eq!(item.dataForType(&NSString::from_str(kind)).unwrap().to_vec(), value.as_bytes());
                }
            }
        });
    }
}

/// Text that clipboard history apps, the app included, are asked not to record
/// (the nspasteboard.org concealed type): for secrets such as the LAN
/// transfer pairing link.
pub fn set_private_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        clear_for_own_write(&pb);
        let written = pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
            && pb.setString_forType(&NSString::from_str(""), &NSString::from_str("org.nspasteboard.ConcealedType"));
        if written {
            Ok(())
        } else {
            Err("Failed to write the clipboard".to_string())
        }
    });

}

pub fn get_clipboard_text() -> Option<String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        unsafe { pb.stringForType(NSPasteboardTypeString) }.map(|s| s.to_string())
    });

}

/// Pasteboard types that password managers and similar tools add so clipboard
/// history apps never record the content (see nspasteboard.org).
#[cfg(target_os = "macos")]
const PRIVATE_PASTEBOARD_TYPES: &[&str] = &[
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
    "org.nspasteboard.AutoGeneratedType",
    "de.petermaurer.TransientPasteboardType",
    "com.agilebits.onepassword",
];

pub fn is_clipboard_marked_private() -> bool {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        pb.types().is_some_and(|types| {
            types
                .iter()
                .any(|t| PRIVATE_PASTEBOARD_TYPES.contains(&t.to_string().as_str()))
        })
    });

}

pub fn get_clipboard_sequence_number() -> u32 {
    #[cfg(target_os = "macos")]
    {
        // Try getting the actual change count from NSPasteboard for maximum efficiency.
        let _change_count = autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.changeCount() as u32
        });

        // We still check the signature to avoid false positives with app-set clipboard
        // but change_count is our primary trigger.
        let sig = compute_clipboard_signature();
        let guard = LAST_SIG.get_or_init(|| Mutex::new(0));
        let mut last_sig = guard.lock().unwrap();

        if *last_sig != sig {
            *last_sig = sig;
            // Use change_count as a seed or just increment our own SEQ.
            // Using our own SEQ is safer for our internal logic.
            SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
        } else {
            SEQ.load(Ordering::Relaxed)
        }
    }

}

pub fn get_clipboard_image() -> Option<ImageData> {
    None
}

pub fn get_clipboard_files() -> Option<Vec<String>> {
    autoreleasepool(|_| file_paths_from(&NSPasteboard::generalPasteboard()))
}

fn file_paths_from(pb: &NSPasteboard) -> Option<Vec<String>> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    let options = NSDictionary::<NSString, objc2::runtime::AnyObject>::new();
    let urls = unsafe { pb.readObjectsForClasses_options(&classes, Some(&options)) }?;
    let paths: Vec<_> = urls.iter().filter_map(|item| {
        // The pasteboard was asked to instantiate only NSURL.
        let url: Retained<NSURL> = unsafe { Retained::cast_unchecked(item) };
        url.isFileURL().then(|| url.path())?.map(|path| path.to_string())
    }).collect();
    (!paths.is_empty()).then_some(paths)
}

pub fn get_clipboard_raw_format(_name: &str) -> Option<Vec<u8>> {
    None
}

/// Image types read as-is, best first. GIF keeps its animation, PNG its alpha
/// and colour profile; decoding the TIFF that apps also offer (what arboard
/// reads) flattened GIFs to one frame and cost a full decode per copy.
#[cfg(target_os = "macos")]
const RAW_IMAGE_TYPES: &[(&str, &str)] = &[
    ("com.compuserve.gif", "gif"),
    ("public.png", "png"),
    ("public.jpeg", "jpg"),
    ("org.webmproject.webp", "webp"),
    ("com.microsoft.bmp", "bmp"),
    ("public.heic", "heic"),
    ("public.heif", "heic"),
    ("public.tiff", "tiff"),
];

/// The clipboard image in its original encoding, with its file extension.
pub fn get_clipboard_image_bytes(max_bytes: usize) -> Option<(Vec<u8>, &'static str)> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        RAW_IMAGE_TYPES.iter().find_map(|(uti, ext)| {
            let data = pb.dataForType(&NSString::from_str(uti))?;
            (!data.is_empty() && data.len() <= max_bytes).then(|| (data.to_vec(), *ext))
        })
    });

}

pub fn encode_clipboard_png(bytes: &[u8], max_pixels: usize) -> Option<Vec<u8>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    autoreleasepool(|_| {
        let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(bytes))?;
        let width = usize::try_from(rep.pixelsWide()).ok()?;
        let height = usize::try_from(rep.pixelsHigh()).ok()?;
        if width.checked_mul(height)? > max_pixels {
            return None;
        }
        unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }
        .map(|data| data.to_vec())
    })
}

/// Put an image on the pasteboard the way browsers and Finder do: the original
/// bytes under their own type, a static PNG (and TIFF, for older apps) for
/// readers that want a bitmap, and optionally the file itself so apps that take
/// files (chat apps, Finder) get the original, e.g. an animated GIF.
pub fn set_clipboard_image(
    original: &[u8],
    extension: &str,
    static_png: Option<&[u8]>,
    file_path: Option<&str>,
) -> Result<(), String> {
    autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        clear_for_own_write(&pb);
        write_image_formats(&pb, original, extension, static_png, file_path)
    })
}

fn write_image_formats(pb: &NSPasteboard, original: &[u8], extension: &str,
    static_png: Option<&[u8]>, file_path: Option<&str>) -> Result<(), String> {
    use objc2_app_kit::{NSBitmapImageRep, NSPasteboardTypeFileURL, NSPasteboardTypeTIFF};

    let original_type = match extension {
        "gif" => "com.compuserve.gif",
        "jpg" | "jpeg" => "public.jpeg",
        "webp" => "org.webmproject.webp",
        "bmp" => "com.microsoft.bmp",
        "heic" => "public.heic",
        _ => "public.png",
    };
    let ns_type = NSString::from_str(original_type);
    if !pb.setData_forType(Some(&NSData::with_bytes(original)), &ns_type) {
        return Err("clipboard_write_failed".into());
    }

    let png = static_png.or((original_type == "public.png").then_some(original));
    if let Some(png) = png {
        let png_data = NSData::with_bytes(png);
        if original_type != "public.png" {
            unsafe { pb.setData_forType(Some(&png_data), NSPasteboardTypePNG) };
        }
        if let Some(tiff) = NSBitmapImageRep::imageRepWithData(&png_data)
            .and_then(|rep| rep.TIFFRepresentation())
        {
            unsafe { pb.setData_forType(Some(&tiff), NSPasteboardTypeTIFF) };
        }
    }

    if let Some(path) = file_path {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let url_string = url.absoluteString().ok_or("clipboard_write_failed")?;
        if !unsafe { pb.setString_forType(&url_string, NSPasteboardTypeFileURL) } {
            return Err("clipboard_write_failed".into());
        }
    }
    Ok(())
}

pub fn get_clipboard_html() -> Option<String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        unsafe { pb.stringForType(NSPasteboardTypeHTML) }.map(|s| s.to_string())
    });

}

pub fn get_clipboard_rtf(max_bytes: usize) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        let data = unsafe { pb.dataForType(NSPasteboardTypeRTF) }?;
        (data.len() <= max_bytes).then(|| data.to_vec())
    });

}

pub fn set_clipboard_files(paths: Vec<String>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        if paths.is_empty() {
            return Ok(());
        }

        let pb = NSPasteboard::generalPasteboard();
        clear_for_own_write(&pb);

        let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
            Vec::with_capacity(paths.len());
        for path in &paths {
            let ns_path = NSString::from_str(path);
            let url = NSURL::fileURLWithPath(&ns_path);
            let proto = ProtocolObject::from_retained(url);
            objects.push(proto);
        }

        let ns_array = NSArray::from_retained_slice(&objects);
        if pb.writeObjects(&ns_array) {
            Ok(())
        } else {
            Err("Failed to write file objects to pasteboard".to_string())
        }
    });

}

pub fn set_clipboard_text_html_and_image(
    text: &str,
    html: &str,
    png_bytes: Option<Vec<u8>>,
) -> Result<(), String> {
    set_clipboard_text_html_rtf_and_image(text, html, None, png_bytes)
}

pub fn set_clipboard_text_html_rtf_and_image(
    text: &str,
    html: &str,
    rtf_bytes: Option<Vec<u8>>,
    png_bytes: Option<Vec<u8>>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        clear_for_own_write(&pb);

        let ns_text = NSString::from_str(text);
        unsafe { pb.setString_forType(&ns_text, NSPasteboardTypeString) };

        if !html.is_empty() {
            let ns_html = NSString::from_str(html);
            unsafe { pb.setString_forType(&ns_html, NSPasteboardTypeHTML) };
        }

        if let Some(bytes) = rtf_bytes {
            let ns_data = NSData::from_vec(bytes);
            unsafe { pb.setData_forType(Some(&ns_data), NSPasteboardTypeRTF) };
        }

        // The fallback may be a GIF or JPEG; label it by its real type (it used
        // to go out as PNG), and give GIFs a static PNG for bitmap-only readers.
        if let Some(bytes) = png_bytes {
            let (uti, static_png) = if bytes.starts_with(b"GIF") {
                let first_frame = image::load_from_memory(&bytes).ok().and_then(|img| {
                    let mut png = Vec::new();
                    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .ok()
                        .map(|_| png)
                });
                ("com.compuserve.gif", first_frame)
            } else if bytes.starts_with(b"\xFF\xD8\xFF") {
                ("public.jpeg", None)
            } else {
                ("public.png", None)
            };
            let ns_data = NSData::from_vec(bytes);
            pb.setData_forType(Some(&ns_data), &NSString::from_str(uti));
            if let Some(png) = static_png {
                unsafe { pb.setData_forType(Some(&NSData::from_vec(png)), NSPasteboardTypePNG) };
            }
        }

        Ok(())
    });

}

pub fn set_clipboard_text_and_html(text: &str, html: &str) -> Result<(), String> {
    set_clipboard_text_html_rtf_and_image(text, html, None, None)
}

pub fn append_clipboard_text_and_html(_text: &str, _html: &str) -> Result<(), String> {
    Ok(())
}

pub fn set_clipboard_image_with_formats(
    _data: ImageData,
    _gif_data: Option<&Vec<u8>>,
    _png_data: Option<&Vec<u8>>,
    _file_path: Option<&str>,
) -> Result<Option<String>, String> {
    Ok(None)
}
pub fn convert_rtf_to_html(rtf_bytes: &[u8]) -> Option<String> {
    if rtf_bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut command = Command::new("/usr/bin/textutil");
    command.args([
        "-convert",
        "html",
        "-stdin",
        "-stdout",
        "-format",
        "rtf",
        "-encoding",
        "UTF-8",
    ]);
    let output = exchange_subprocess_output(&mut command, rtf_bytes)?;
    let html = String::from_utf8(output).ok()?.trim().to_string();
    (!html.is_empty()).then_some(html)
}

fn exchange_subprocess_output(command: &mut Command, input: &[u8]) -> Option<Vec<u8>> {
    use std::time::{Duration, Instant};
    const MAX_OUTPUT: u64 = 16 * 1024 * 1024;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    std::thread::scope(|threads| {
        let writer = threads.spawn(move || stdin.write_all(input));
        let reader = threads.spawn(move || {
            let mut output = Vec::new();
            stdout.take(MAX_OUTPUT + 1).read_to_end(&mut output)?;
            Ok::<_, std::io::Error>(output)
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        writer.join().ok()?.ok()?;
        let output = reader.join().ok()?.ok()?;
        (status.success() && output.len() as u64 <= MAX_OUTPUT).then_some(output)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a GUI session with access to the macOS pasteboard server"]
    fn a_new_copy_of_the_same_text_has_its_own_change_count() {
        use objc2_app_kit::NSPasteboardItem;
        autoreleasepool(|_| {
            let pasteboard = NSPasteboard::pasteboardWithUniqueName();
            let write_text = || {
                let item = NSPasteboardItem::new();
                assert!(unsafe {
                    item.setString_forType(&NSString::from_str("same text"), NSPasteboardTypeString)
                });
                assert!(pasteboard.writeObjects(&NSArray::from_retained_slice(&[
                    ProtocolObject::from_retained(item),
                ])));
            };
            clear_for_own_write(&pasteboard);
            write_text();
            assert!(is_own_change(pasteboard.changeCount()));
            pasteboard.clearContents();
            write_text();
            assert!(!is_own_change(pasteboard.changeCount()));
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn finder_file_url_and_image_are_on_the_same_pasteboard_item() {
        use objc2_app_kit::NSPasteboardTypeFileURL;
        let root = tempfile::tempdir().unwrap();
        let photo = root.path().join("Original photo.png");
        image::RgbImage::new(8, 5).save(&photo).unwrap();
        let bytes = std::fs::read(&photo).unwrap();
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            write_image_formats(&pb, &bytes, "png", None, photo.to_str()).unwrap();
            assert_eq!(file_paths_from(&pb).unwrap(), [photo.to_str().unwrap()]);
            let items = pb.pasteboardItems().unwrap();
            assert_eq!(items.len(), 1);
            let item = items.firstObject().unwrap();
            unsafe {
                let url = NSURL::URLWithString(&item.stringForType(NSPasteboardTypeFileURL).unwrap()).unwrap();
                assert_eq!(url.path().unwrap().to_string(), photo.to_str().unwrap());
                assert_eq!(item.dataForType(NSPasteboardTypePNG).unwrap().to_vec(), bytes);
            }
            pb.clearContents();
        });
    }

    #[test]
    fn duplex_subprocess_drains_output_while_writing_input() {
        let input = b"copied rich text\n".repeat(64 * 1024);
        let output = exchange_subprocess_output(&mut Command::new("/bin/cat"), &input).unwrap();
        assert_eq!(output, input);
    }

    #[test]
    fn converts_an_rtf_document_larger_than_a_pipe() {
        let input = format!(
            "{{\\rtf1\\ansi {} final text}}",
            "bold \\b1 example\\b0 \\par\n".repeat(6000)
        );
        let html = convert_rtf_to_html(input.as_bytes()).unwrap();
        assert!(html.contains("final text"));
        assert!(html.contains("example"));
    }
}

/// 只有确认没有文件时才返回空列表。读取失败、正在写入或只读出部分文件时保留附件。
pub(crate) fn clipboard_file_references() -> Option<Vec<String>> {
    let _write = OWN_CHANGE_COUNT.try_lock().ok()?;
    autoreleasepool(|_| file_references_from(&NSPasteboard::generalPasteboard()))
}

fn file_references_from(pb: &NSPasteboard) -> Option<Vec<String>> {
    let count = pb.changeCount();
    let types = pb.types()?;
    let declares_files = types.iter().any(|kind| {
        matches!(kind.to_string().as_str(), "public.file-url" | "NSFilenamesPboardType")
    });
    let mut expected = 0;
    for item in pb.pasteboardItems()?.iter() {
        let kinds = item.types();
        if kinds.iter().any(|kind| kind.to_string() == "public.file-url") {
            expected += 1;
        } else if let Some(kind) = kinds.iter().find(|kind| kind.to_string() == "public.url") {
            let value = item.stringForType(&kind)?;
            let url = NSURL::URLWithString(&value)?;
            if url.isFileURL() {
                expected += 1;
            }
        }
    }
    let files = if expected == 0 && !declares_files {
        Vec::new()
    } else {
        let paths = file_paths_from(pb)?;
        if paths.len() != expected || paths.iter().any(|path| !std::path::Path::new(path).is_absolute()) {
            return None;
        }
        paths
    };
    (pb.types()? == types && pb.changeCount() == count).then_some(files)
}

#[cfg(test)]
#[test]
#[ignore = "requires the macOS pasteboard server"]
fn cleanup_distinguishes_text_files_and_incomplete_file_lists() {
    use objc2_app_kit::NSPasteboardTypeFileURL;
    let root = tempfile::tempdir().unwrap();
    let photo = root.path().join("Photo with spaces.png");
    image::RgbImage::new(8, 5).save(&photo).unwrap();
    let bytes = std::fs::read(&photo).unwrap();
    autoreleasepool(|_| {
        let pb = NSPasteboard::pasteboardWithUniqueName();
        assert!(unsafe { pb.setString_forType(&NSString::from_str("text"), NSPasteboardTypeString) });
        assert_eq!(file_references_from(&pb), Some(Vec::new()));
        pb.clearContents();
        assert_eq!(file_references_from(&pb), Some(Vec::new()));
        write_image_formats(&pb, &bytes, "png", None, photo.to_str()).unwrap();
        assert_eq!(file_references_from(&pb).unwrap(), [photo.to_str().unwrap()]);
        pb.clearContents();
        let valid = NSPasteboardItem::new();
        let invalid = NSPasteboardItem::new();
        let url = NSURL::fileURLWithPath(&NSString::from_str(photo.to_str().unwrap()));
        assert!(pb.setString_forType(&url.absoluteString().unwrap(), &NSString::from_str("public.url")));
        assert_eq!(file_references_from(&pb).unwrap(), [photo.to_str().unwrap()]);
        pb.clearContents();
        assert!(unsafe { valid.setString_forType(&url.absoluteString().unwrap(), NSPasteboardTypeFileURL) });
        assert!(unsafe { invalid.setString_forType(&NSString::from_str("invalid"), NSPasteboardTypeFileURL) });
        let items: [Retained<ProtocolObject<dyn NSPasteboardWriting>>; 2] =
            [valid, invalid].map(ProtocolObject::from_retained);
        assert!(pb.writeObjects(&NSArray::from_retained_slice(&items)));
        assert!(file_references_from(&pb).is_none());
        pb.clearContents();
    });
}
