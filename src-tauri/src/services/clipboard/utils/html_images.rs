use crate::database::{attachment_extension, stable_bytes_hash, PendingAttachments};
use base64::{engine::general_purpose, Engine as _};
use regex::Regex;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use urlencoding::decode;

pub const RICH_IMAGE_FALLBACK_PREFIX: &str = "<!--DEWCLIP_RICH_IMAGE:";
pub const RICH_IMAGE_FALLBACK_SUFFIX: &str = "-->";

fn normalize_image_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        "bmp" => Some("bmp"),
        _ => None,
    }
}

pub(super) fn image_ext_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    let format = image::guess_format(bytes).ok()?;
    match format {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Bmp => Some("bmp"),
        _ => None,
    }
}

pub(super) fn image_mime_by_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/png",
    }
}

fn normalize_html_image_src_candidate(src: &str) -> Option<String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalized = if trimmed.starts_with("data:") {
        trimmed.to_string()
    } else {
        let first_candidate = trimmed
            .split(',')
            .next()
            .unwrap_or(trimmed)
            .split_whitespace()
            .next()
            .unwrap_or(trimmed)
            .trim();
        first_candidate.replace("&amp;", "&")
    };

    if normalized.is_empty()
        || normalized.starts_with("blob:")
        || normalized.starts_with("javascript:")
    {
        return None;
    }

    Some(normalized)
}

fn looks_like_gif_image_src(src: &str) -> bool {
    let lower = src.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }

    lower.starts_with("data:image/gif")
        || lower.contains(".gif")
        || lower.contains("format=gif")
        || lower.contains("fm=gif")
        || lower.contains("mime=image/gif")
        || lower.contains("image/gif")
}

// 默认目录里的地址参与富文本去重，保留空格和中文，只转义会改变地址或 HTML 属性的字符。
pub(crate) fn local_image_url(path: &Path) -> String {
    use std::fmt::Write;
    let mut url = String::from("file://");
    for ch in path.to_string_lossy().chars() {
        if "%#?'\"<>&".contains(ch) {
            write!(url, "%{:02X}", ch as u8).unwrap();
        } else {
            url.push(ch);
        }
    }
    url
}

fn local_path(value: &str) -> &str {
    let path = value.trim_start_matches("file://");
    if path.starts_with('/') && path.chars().nth(2) == Some(':') {
        &path[1..]
    } else {
        path
    }
}

pub(crate) fn fallback_payload_to_path(
    payload: &str,
    is_file: impl Fn(&Path) -> bool,
) -> Option<std::path::PathBuf> {
    let path = local_path(payload.trim());
    if path.is_empty() || path.starts_with("data:image/") {
        return None;
    }
    // 备用图片通常保存普通路径，目录名里的 %20 可能就是这三个字符。
    if !path.contains('%') || is_file(Path::new(path)) {
        return Some(path.into());
    }
    Some(decode(path).unwrap_or_else(|_| path.into()).into_owned().into())
}

pub(crate) fn resolve_local_image_src_path(
    src: &str,
    is_file: impl Fn(&Path) -> bool,
) -> Option<std::path::PathBuf> {
    let is_local = src.starts_with("file://")
        || (src.len() > 2
            && src.chars().nth(1) == Some(':')
            && (src.chars().nth(2) == Some('\\') || src.chars().nth(2) == Some('/')));
    if !is_local {
        return None;
    }

    let mut candidate = local_path(src);

    // 文件名可以直接含 ? 和 #。只从原始地址末尾去掉参数，编码的 %23 和 %3F 始终属于路径。
    loop {
        let decoded = decode(candidate).unwrap_or_else(|_| candidate.into());
        let path = Path::new(decoded.as_ref());
        match candidate.rsplit_once(['?', '#']) {
            Some((shorter, _)) if !is_file(path) => candidate = shorter,
            _ => return Some(path.to_owned()),
        }
    }
}

fn gif_data_url_from_bytes(bytes: &[u8]) -> Option<String> {
    let ext = image_ext_from_bytes(bytes).or_else(|| {
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some("gif")
        } else {
            None
        }
    })?;
    if ext != "gif" {
        return None;
    }

    let b64 = general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{}", image_mime_by_ext(ext), b64))
}

fn image_data_url_from_bytes(bytes: &[u8]) -> Option<String> {
    let ext = image_ext_from_bytes(bytes).or_else(|| {
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some("gif")
        } else {
            None
        }
    })?;

    let b64 = general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{}", image_mime_by_ext(ext), b64))
}

fn resolve_image_src_to_data_url(src: &str) -> Option<String> {
    let value = src.trim();
    if value.starts_with("data:image/") {
        return Some(value.to_string());
    }

    if let Some(path) = resolve_local_image_src_path(value, Path::is_file) {
        let bytes = std::fs::read(&path).ok()?;
        return image_data_url_from_bytes(&bytes);
    }

    None
}

fn resolve_animated_image_src_to_data_url(src: &str) -> Option<String> {
    let value = src.trim();
    if value.starts_with("data:image/gif") {
        return Some(value.to_string());
    }

    if !looks_like_gif_image_src(value) {
        return None;
    }

    if let Some(path) = resolve_local_image_src_path(value, Path::is_file) {
        let bytes = std::fs::read(&path).ok()?;
        return gif_data_url_from_bytes(&bytes);
    }

    None
}

pub fn extract_animated_image_data_url_from_html(html: &str) -> Option<String> {
    if html.trim().is_empty() {
        return None;
    }

    static IMG_TAG_RE: OnceLock<Regex> = OnceLock::new();
    static IMG_ATTR_RE: OnceLock<Regex> = OnceLock::new();

    let img_tag_re = IMG_TAG_RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap());
    let img_attr_re = IMG_ATTR_RE.get_or_init(|| {
        Regex::new(
            r#"(?is)(src|data-src|data-original|data-actualsrc|srcset)\s*=\s*["']([^"']+)["']"#,
        )
        .unwrap()
    });

    for tag in img_tag_re.find_iter(html) {
        for caps in img_attr_re.captures_iter(tag.as_str()) {
            let Some(raw_src) = caps.get(2).map(|m| m.as_str()) else {
                continue;
            };
            let Some(candidate) = normalize_html_image_src_candidate(raw_src) else {
                continue;
            };
            if let Some(data_url) = resolve_animated_image_src_to_data_url(&candidate) {
                return Some(data_url);
            }
        }
    }

    None
}

pub fn extract_first_image_data_url_from_html(html: &str) -> Option<String> {
    if html.trim().is_empty() {
        return None;
    }

    static IMG_TAG_RE: OnceLock<Regex> = OnceLock::new();
    static IMG_ATTR_RE: OnceLock<Regex> = OnceLock::new();

    let img_tag_re = IMG_TAG_RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap());
    let img_attr_re = IMG_ATTR_RE.get_or_init(|| {
        Regex::new(
            r#"(?is)(src|data-src|data-original|data-actualsrc|srcset)\s*=\s*["']([^"']+)["']"#,
        )
        .unwrap()
    });

    for tag in img_tag_re.find_iter(html) {
        for caps in img_attr_re.captures_iter(tag.as_str()) {
            let Some(raw_src) = caps.get(2).map(|m| m.as_str()) else {
                continue;
            };
            let Some(candidate) = normalize_html_image_src_candidate(raw_src) else {
                continue;
            };
            if let Some(data_url) = resolve_image_src_to_data_url(&candidate) {
                return Some(data_url);
            }
        }
    }

    None
}

pub fn extract_animated_image_data_url_from_text(text: &str) -> Option<String> {
    let candidate = normalize_html_image_src_candidate(text)?;
    resolve_animated_image_src_to_data_url(&candidate)
}

pub fn attach_rich_image_fallback(html: &str, payload: &str) -> String {
    let mut out = String::with_capacity(
        html.len()
            + RICH_IMAGE_FALLBACK_PREFIX.len()
            + RICH_IMAGE_FALLBACK_SUFFIX.len()
            + payload.len()
            + 1,
    );
    out.push_str(html.trim_end());
    out.push('\n');
    out.push_str(RICH_IMAGE_FALLBACK_PREFIX);
    out.push_str(payload);
    out.push_str(RICH_IMAGE_FALLBACK_SUFFIX);
    out
}

pub fn split_rich_html_and_image_fallback(html: &str) -> (String, Option<String>) {
    if let Some(start) = html.rfind(RICH_IMAGE_FALLBACK_PREFIX) {
        let marker_start = start + RICH_IMAGE_FALLBACK_PREFIX.len();
        if let Some(end_rel) = html[marker_start..].find(RICH_IMAGE_FALLBACK_SUFFIX) {
            let marker_end = marker_start + end_rel;
            let mut cleaned = String::with_capacity(html.len());
            cleaned.push_str(&html[..start]);
            cleaned.push_str(&html[marker_end + RICH_IMAGE_FALLBACK_SUFFIX.len()..]);
            let payload = html[marker_start..marker_end].trim().to_string();
            return (cleaned.trim().to_string(), Some(payload));
        }
    }
    (html.to_string(), None)
}

pub fn externalize_rich_image_fallback(
    html: &str,
    data_dir: &Path,
    pending: &mut PendingAttachments,
) -> String {
    let (clean_html, payload_opt) = split_rich_html_and_image_fallback(html);
    let Some(payload) = payload_opt else {
        return html.to_string();
    };

    if !payload.starts_with("data:image/") {
        return html.to_string();
    }

    if let Some(saved_path) = payload.split_once(',').and_then(|(_, encoded)| {
        let bytes = general_purpose::STANDARD.decode(encoded).ok()?;
        let extension = attachment_extension(&bytes, "png");
        pending.write(
            &data_dir.join("attachments"),
            &bytes,
            extension,
            stable_bytes_hash(&bytes),
        )
    }) {
        let base_html = if clean_html.trim().is_empty() {
            html
        } else {
            clean_html.as_str()
        };
        return attach_rich_image_fallback(base_html, &saved_path.to_string_lossy());
    }

    html.to_string()
}

pub(super) fn html_image_sources() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(
        r#"(?i)(<img\b[^>]*?\s+src\s*=\s*["'])([^"']+)(["'][^>]*>)(?:<!--DEWCLIP_REMOTE_SRC:([A-Za-z0-9+/=]+)-->)?"#,
    ).expect("image source pattern"))
}

fn local_image_bytes(src: &str) -> Option<(Vec<u8>, std::path::PathBuf)> {
    let path = resolve_local_image_src_path(src, Path::is_file)?;
    let file = std::fs::File::open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((super::super::MAX_CAPTURE_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= super::super::MAX_CAPTURE_IMAGE_BYTES).then_some((bytes, path))
}

pub fn embed_local_images(html: &str) -> String {
    html_image_sources()
        .replace_all(html, |caps: &regex::Captures| {
            if let Some((data, path)) = local_image_bytes(&caps[2]) {
                let ext = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or("png");
                let mime = if ext.eq_ignore_ascii_case("svg") {
                    "image/svg+xml"
                } else {
                    image_mime_by_ext(normalize_image_ext(ext).unwrap_or("png"))
                };
                let data = general_purpose::STANDARD.encode(data);
                format!("{}data:{mime};base64,{data}{}", &caps[1], &caps[3])
            } else {
                caps[0].to_string()
            }
        })
        .into_owned()
}

pub fn process_local_images_in_html(
    html: &str,
    data_dir: &Path,
    pending: &mut PendingAttachments,
) -> String {
    let attachments = data_dir.join("attachments");
    html_image_sources()
        .replace_all(html, |caps: &regex::Captures| {
            let Some((data, path)) = local_image_bytes(&caps[2]) else {
                return caps[0].to_string();
            };
            if path.starts_with(&attachments) {
                pending.protect(&path);
                return caps[0].to_string();
            }
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("png")
                .to_ascii_lowercase();
            let Some(target) = pending.write(&attachments, &data, &ext, stable_bytes_hash(&data))
            else {
                return caps[0].to_string();
            };
            format!("{}{}{}", &caps[1], local_image_url(&target), &caps[3])
        })
        .into_owned()
}
