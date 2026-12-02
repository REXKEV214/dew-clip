use crate::infrastructure::app_path::canonical_app_path;
use serde_json::json;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(target_os = "macos")]
use objc2::rc::autoreleasepool;
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSImage, NSWorkspace,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};

#[cfg(target_os = "macos")]
#[link(name = "UniformTypeIdentifiers", kind = "framework")]
extern "C" {}

static ICON_WRITER: Mutex<()> = Mutex::new(());
const ICON_PIXELS: isize = 64;

pub async fn launch_uwp_with_file(
    _package: &str,
    _file: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // macOS equivalent: open -a or similar
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum AppAssociation {
    WebLink,
    Extension(String),
}

fn app_association(content_type: &str) -> AppAssociation {
    let normalized = content_type.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "url" | "link" => AppAssociation::WebLink,
        "text" | "code" => AppAssociation::Extension("txt".into()),
        "rich_text" => AppAssociation::Extension("html".into()),
        "image" => AppAssociation::Extension("png".into()),
        "video" => AppAssociation::Extension("mp4".into()),
        _ => AppAssociation::Extension(normalized.trim_start_matches('.').into()),
    }
}

fn app_bundle(path: &Path) -> Option<(PathBuf, String)> {
    let path = canonical_app_path(path)?;
    let name = path.file_stem()?.to_string_lossy().into_owned();
    Some((path, name))
}

fn ordered_app_bundles(paths: impl IntoIterator<Item = PathBuf>, default: Option<&Path>) -> Vec<Value> {
    let default = default.and_then(app_bundle);
    let mut seen = HashSet::new();
    let mut apps: Vec<_> = default
        .iter()
        .cloned()
        .chain(paths.into_iter().filter_map(|path| app_bundle(&path)))
        .filter(|(path, _)| seen.insert(path.clone()))
        .collect();
    apps.sort_by_cached_key(|(path, name)| (
        default.as_ref().is_none_or(|(default_path, _)| default_path != path),
        name.to_lowercase(),
        path.clone(),
    ));
    apps.into_iter()
        .map(|(path, name)| json!({ "name": name, "path": path.to_string_lossy() }))
        .collect()
}

pub fn scan_installed_apps() -> Vec<Value> {
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];

    if let Ok(home) = std::env::var("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }

    let paths = roots.into_iter()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flat_map(|entries| entries.filter_map(|entry| entry.ok().map(|entry| entry.path())));
    ordered_app_bundles(paths, None)
}

fn lookup_apps(
    content_type: &str,
    include_associated: bool,
) -> (Option<Retained<NSURL>>, Option<Retained<NSArray<NSURL>>>) {
    let workspace = NSWorkspace::sharedWorkspace();
    match app_association(content_type) {
        AppAssociation::WebLink => {
            let url = NSURL::URLWithString(&NSString::from_str("https://example.com"))
                .expect("valid HTTPS URL");
            (
                workspace.URLForApplicationToOpenURL(&url),
                include_associated.then(|| workspace.URLsForApplicationsToOpenURL(&url)),
            )
        }
        AppAssociation::Extension(ext) if !ext.is_empty() => unsafe {
            // The offline objc2 crates lack a binding for UTType.
            let ty: Option<Retained<AnyObject>> = objc2::msg_send![
                objc2::class!(UTType), typeWithFilenameExtension: &*NSString::from_str(&ext)
            ];
            let Some(ty) = ty else {
                return (None, None);
            };
            let default = objc2::msg_send![&*workspace, URLForApplicationToOpenContentType: &*ty];
            let associated = include_associated.then(|| {
                objc2::msg_send![&*workspace, URLsForApplicationsToOpenContentType: &*ty]
            });
            (default, associated)
        },
        AppAssociation::Extension(_) => (None, None),
    }
}

fn app_url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|path| PathBuf::from(path.to_string()))
}

pub fn get_system_default_app(content_type: &str) -> String {
    autoreleasepool(|_| {
        let (default, _) = lookup_apps(content_type, false);
        default.as_deref().and_then(app_url_path)
            .and_then(|path| app_bundle(&path))
            .map(|(_, name)| name)
            .unwrap_or_default()
    })
}

pub fn get_associated_apps(extension: &str) -> Vec<Value> {
    autoreleasepool(|_| {
        let (default, associated) = lookup_apps(extension, true);
        let default = default.as_deref().and_then(app_url_path);
        let paths = associated.iter().flat_map(|apps| {
            (0..apps.count()).filter_map(|index| app_url_path(&apps.objectAtIndex(index)))
        });
        ordered_app_bundles(paths, default.as_deref())
    })
}

fn bundle_path_from_target(path: &Path) -> Option<PathBuf> {
    let path_str = path.to_string_lossy();
    if let Some(idx) = path_str.find(".app/") {
        return Some(PathBuf::from(&path_str[..idx + 4]));
    }

    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("app"))
        .unwrap_or(false)
    {
        return Some(path.to_path_buf());
    }

    None
}

fn normalize_icon_cache_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let candidate = Path::new(trimmed);
    if let Ok(resolved) = std::fs::canonicalize(candidate) {
        if let Some(bundle) = bundle_path_from_target(&resolved) {
            return bundle.to_string_lossy().to_string();
        }
        return resolved.to_string_lossy().to_string();
    }

    if let Some(bundle) = bundle_path_from_target(candidate) {
        return bundle.to_string_lossy().to_string();
    }

    trimmed.to_string()
}

/// A directory or app keeps its Finder icon. Ordinary files share the system
/// icon for their extension, including files with no extension.
fn file_icon_key(path: &str) -> (String, bool) {
    let path = Path::new(path);
    if path.is_dir() || bundle_path_from_target(path).is_some() {
        return (normalize_icon_cache_key(&path.to_string_lossy()), true);
    }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    (extension.to_ascii_lowercase(), false)
}

fn draw_icon(image: &NSImage) -> Result<Vec<u8>, String> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), ICON_PIXELS, ICON_PIXELS, 8, 4,
            true, false, NSDeviceRGBColorSpace, ICON_PIXELS * 4, 32,
        )
    }.ok_or("Could not allocate icon bitmap")?;
    let pixels = bitmap.bitmapData();
    if pixels.is_null() {
        return Err("Icon bitmap has no pixels".into());
    }
    // The bitmap owns a tightly packed RGBA buffer with the dimensions above.
    unsafe { pixels.write_bytes(0, (ICON_PIXELS * ICON_PIXELS * 4) as usize) };
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)
        .ok_or("Could not create icon graphics context")?;
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ICON_PIXELS as f64, ICON_PIXELS as f64)),
        NSRect::ZERO, NSCompositingOperation::Copy, 1.0,
    );
    NSGraphicsContext::setCurrentContext(previous.as_deref());
    let properties = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
    unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties) }
        .map(|data| data.to_vec()).ok_or_else(|| "Could not encode icon PNG".into())
}

fn cached_icon(cache: &Path, key: &str, by_path: bool) -> Result<Option<String>, String> {
    use sha2::{Digest, Sha256};

    let namespace = if by_path { "path" } else { "extension" };
    let hash = Sha256::digest(format!("{namespace}:{key}").as_bytes());
    let versioned_path = || cache.join(format!("{hash:x}"))
        .join(format!("{}.png", icon_source_version(Path::new(key))));
    let mut path = if by_path {
        versioned_path()
    } else {
        cache.join(format!("{hash:x}.png"))
    };
    if !path.is_file() {
        // Concurrent requests (including from the capsule) share one renderer.
        let _guard = ICON_WRITER.lock().unwrap();
        if by_path {
            if !Path::new(key).exists() { return Ok(None); }
            path = versioned_path();
        }
        if !path.is_file() {
            let bytes = autoreleasepool(|_| {
                let workspace = NSWorkspace::sharedWorkspace();
                let name = NSString::from_str(key);
                #[allow(deprecated)]
                let image = if by_path {
                    workspace.iconForFile(&name)
                } else {
                    workspace.iconForFileType(&name)
                };
                draw_icon(&image)
            })?;
            let dir = path.parent().expect("icon cache file has a parent");
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
            crate::app::commands::thumbnail_cmd::write_atomically(&path, &bytes)
                .map_err(|error| error.to_string())?;
            if by_path {
                for previous in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
                    let previous = previous.path();
                    if previous != path && previous.extension().is_some_and(|ext| ext == "png") {
                        let _ = std::fs::remove_file(previous);
                    }
                }
            }
        }
    }
    path.into_os_string().into_string().map(Some).map_err(|_| "Icon cache path is not UTF-8".into())
}

fn icon_source_version(path: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut mark = |source: &Path| {
        if let Ok(meta) = source.metadata() {
            hash.update(source.as_os_str().as_encoded_bytes());
            for value in [meta.ino(), meta.len(), meta.ctime() as u64, meta.ctime_nsec() as u64] {
                hash.update(value.to_le_bytes());
            }
        }
    };
    mark(path);
    mark(&path.join("Icon\r"));
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")) {
        let info = path.join("Contents/Info.plist");
        let resources = path.join("Contents/Resources");
        mark(&info);
        mark(&resources.join("Assets.car"));
        if let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(info) {
            if let Some(name) = dict.get("CFBundleIconFile").and_then(plist::Value::as_string) {
                let mut icon = resources.join(name);
                if icon.extension().is_none() { icon.set_extension("icns"); }
                mark(&icon);
            }
        }
    }
    format!("{:x}", hash.finalize())
}

pub fn get_executable_icon(executable_path: &str, cache: &Path) -> Result<Option<String>, String> {
    let path = normalize_icon_cache_key(executable_path);
    if path.is_empty() {
        return Ok(None);
    }
    cached_icon(cache, &path, true)
}

pub fn get_file_icon(file_path: &str, cache: &Path) -> Result<Option<String>, String> {
    let file_path = file_path.trim();
    if file_path.is_empty() {
        return Ok(None);
    }
    let (key, by_path) = file_icon_key(file_path);
    cached_icon(cache, &key, by_path)
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn activate_app_by_pid(pid: i32) -> bool {
    use objc2_app_kit::NSApplicationActivationOptions;
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let apps = workspace.runningApplications();
        for i in 0..apps.count() {
            let app = apps.objectAtIndex(i);
            if app.processIdentifier() == pid {
                return app.activateWithOptions(
                    NSApplicationActivationOptions::ActivateIgnoringOtherApps,
                );
            }
        }
        false
    })
}

/// Soft activation for overlay show — restores keyboard without yanking windows.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn activate_app_by_pid_soft(pid: i32) -> bool {
    use objc2_app_kit::NSApplicationActivationOptions;
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let apps = workspace.runningApplications();
        for i in 0..apps.count() {
            let app = apps.objectAtIndex(i);
            if app.processIdentifier() == pid {
                // Empty options: prefer keyboard restore without forcing our
                // panel under other apps or stealing the next click.
                return app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
        false
    })
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn activate_app_by_name(name: &str) -> bool {
    use objc2_app_kit::NSApplicationActivationOptions;
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let apps = workspace.runningApplications();
        let target_name = name.to_lowercase();
        for i in 0..apps.count() {
            let app = apps.objectAtIndex(i);
            if let Some(bundle_name) = app.localizedName().map(|s| s.to_string()) {
                if bundle_name.to_lowercase() == target_name {
                    return app.activateWithOptions(
                        NSApplicationActivationOptions::ActivateIgnoringOtherApps,
                    );
                }
            }
        }
        false
    })
}

#[cfg(test)]
mod association_tests {
    use super::{app_association, ordered_app_bundles, AppAssociation};
    use std::os::unix::fs::symlink;

    #[test]
    fn web_links_and_html_files_use_separate_associations() {
        for content_type in ["url", "link"] {
            assert_eq!(app_association(content_type), AppAssociation::WebLink);
        }
        for (content_type, ext) in [
            ("rich_text", "html"), (".html", "html"), ("text", "txt"), ("code", "txt"),
            ("image", "png"), ("video", "mp4"), (" .PDF ", "pdf"),
        ] {
            assert_eq!(app_association(content_type), AppAssociation::Extension(ext.into()));
        }
    }

    #[test]
    fn associations_use_existing_unique_bundles_with_default_first() {
        let root = std::env::temp_dir().join(format!("dewclip-apps-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        for name in ["z Default.app", "beta.APP", "Alpha.app", "other"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        symlink(root.join("Alpha.app"), root.join("alias.app")).unwrap();
        let paths = ["beta.APP", "Alpha.app", "missing.app", "other", "alias.app"]
            .map(|name| root.join(name));
        let apps = ordered_app_bundles(paths, Some(&root.join("z Default.app")));
        let names: Vec<_> = apps.iter().map(|app| app["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["z Default", "Alpha", "beta"]);
        assert_eq!(
            apps[1]["path"], root.join("Alpha.app").canonicalize().unwrap().to_str().unwrap()
        );
        let default = root.join("z Default.app");
        let default_alias = root.join("default alias.app");
        symlink(&default, &default_alias).unwrap();
        assert_eq!(ordered_app_bundles([default_alias], Some(&default)).len(), 1);
        assert_eq!(ordered_app_bundles([], Some(&default))[0]["name"], "z Default");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    #[test]
    fn png_icons_are_drawn_at_display_size() {
        autoreleasepool(|_| {
            let workspace = NSWorkspace::sharedWorkspace();
            let icon = workspace.iconForFile(&NSString::from_str("/System/Applications/TextEdit.app"));
            let png = draw_icon(&icon).unwrap();
            let decoded = image::load_from_memory(&png).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (64, 64));
        });
    }

    #[test]
    fn file_icons_share_extensions_but_keep_directory_and_application_paths() {
        let dir = std::env::temp_dir().join(format!("dewclip-icons-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let folder = dir.join("folder.pdf");
        let app = dir.join("Example.app");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&app).unwrap();
        let cache = dir.join("icons");
        let first = dir.join("first.TXT");
        let second = dir.join("other.txt");
        for file in [&first, &second] {
            std::fs::write(file, "icon test").unwrap();
        }
        let icon = |path: &Path| get_file_icon(path.to_str().unwrap(), &cache).unwrap().unwrap();
        std::thread::scope(|scope| {
            let first = scope.spawn(|| icon(&first));
            let second = scope.spawn(|| icon(&second));
            assert_eq!(first.join().unwrap(), second.join().unwrap());
        });
        assert_ne!(icon(&first), icon(&folder));
        assert_ne!(icon(&folder), icon(&app));
        assert_eq!(icon(&app), get_executable_icon(app.to_str().unwrap(), &cache).unwrap().unwrap());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 3);
        let folder_icon = icon(&folder);
        std::fs::write(folder.join("Icon\r"), []).unwrap();
        assert_ne!(icon(&folder), folder_icon);
        let resources = app.join("Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleIconFile".into(), "Example".into());
        plist::Value::Dictionary(info).to_file_binary(app.join("Contents/Info.plist")).unwrap();
        let resource = resources.join("Example.icns");
        std::fs::write(&resource, []).unwrap();
        let previous = icon(&app);
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/app.icns"), &resource).unwrap();
        assert_ne!(icon(&app), previous);
        assert_eq!(icon(&first), icon(&second));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
