use crate::database::{attachment_extension, is_text_type, stable_bytes_hash, PendingAttachments};
use crate::domain::models::ClipboardEntry;
use base64::{engine::general_purpose, Engine as _};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use urlencoding::decode;

const HTML_PREVIEW_MAX_CHARS: usize = 5000;
const HTML_PREVIEW_MAX_ROWS: usize = 10;
const HTML_TRUNCATION_SUFFIX: &str = "... [HTML Truncated]";
const TEXT_PREVIEW_MAX_CHARS: usize = 500;
const TEXT_PREVIEW_TRUNCATED_CHARS: usize = TEXT_PREVIEW_MAX_CHARS - 3;
const RICH_TEXT_PREVIEW_FALLBACK: &str = "[Rich Text Content]";
pub const RICH_IMAGE_FALLBACK_PREFIX: &str = "<!--DEWCLIP_RICH_IMAGE:";
pub const RICH_IMAGE_FALLBACK_SUFFIX: &str = "-->";
pub const RICH_NAMED_FORMATS_PREFIX: &str = "<!--DEWCLIP_RICH_FORMATS:";
pub const RICH_NAMED_FORMATS_SUFFIX: &str = "-->";
const REMOTE_IMAGE_TIMEOUT_SECS: u64 = 4;
const REMOTE_IMAGE_REDIRECTS: usize = 8;

#[derive(Serialize, Deserialize)]
struct StoredNamedClipboardFormat {
    name: String,
    data_base64: String,
}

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

fn image_ext_from_bytes(bytes: &[u8]) -> Option<&'static str> {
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

fn image_mime_by_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/png",
    }
}

fn normalize_remote_img_url(src: &str) -> Option<reqwest::Url> {
    if src.chars().any(char::is_control) {
        return None;
    }
    let trimmed = src.trim();
    let url = if trimmed.starts_with("//") {
        reqwest::Url::parse(&format!("https:{trimmed}")).ok()?
    } else if trimmed.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://")) {
        reqwest::Url::parse(trimmed).ok()?
    } else {
        return None;
    };
    valid_remote_url(&url).then_some(url)
}

fn valid_remote_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    url.host_str().is_some_and(|host| {
        let host = host.trim_end_matches('.');
        !host.is_empty()
            && host != "localhost"
            && ![".localhost", ".local", ".internal"].iter().any(|suffix| host.ends_with(suffix))
    })
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || first == 0
                || first >= 224
                || (first == 100 && (64..128).contains(&second))
                || matches!((first, second, third), (192, 0, 0) | (192, 88, 99))
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_forbidden_ip(mapped.into());
            }
            let [first, second, ..] = ip.segments();
            // Public unicast only, excluding special-purpose, transition and documentation blocks.
            first & 0xe000 != 0x2000
                || (first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                || first == 0x2002
                || (first == 0x3fff && second < 0x1000)
        }
    }
}

fn validate_remote_url_and_resolve(url: &reqwest::Url) -> Option<ValidatedImageAddresses> {
    if !valid_remote_url(url) {
        return None;
    }
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    let addresses = if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        (host, port).to_socket_addrs().ok()?.collect()
    };
    ValidatedImageAddresses::new(addresses)
}

fn remote_image_redirect(url: &reqwest::Url, location: &str) -> Option<reqwest::Url> {
    if location.chars().any(char::is_control) {
        return None;
    }
    let next = url.join(location).ok()?;
    valid_remote_url(&next).then_some(next)
}

struct ValidatedImageAddresses(Vec<SocketAddr>);

impl ValidatedImageAddresses {
    fn new(addresses: Vec<SocketAddr>) -> Option<Self> {
        (!addresses.is_empty() && !addresses.iter().any(|addr| is_forbidden_ip(addr.ip())))
            .then_some(Self(addresses))
    }
}

impl reqwest::dns::Resolve for ValidatedImageAddresses {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let addresses: reqwest::dns::Addrs = Box::new(self.0.clone().into_iter());
        Box::pin(async move { Ok(addresses) })
    }
}

fn fetch_remote_image(
    mut url: reqwest::Url,
    max_bytes: usize,
    enabled: &AtomicBool,
) -> Option<(Vec<u8>, &'static str)> {
    for hop in 0..=REMOTE_IMAGE_REDIRECTS {
        if !enabled.load(Ordering::Relaxed) {
            return None;
        }
        let addresses = validate_remote_url_and_resolve(&url)?;
        // Pin this hop to the checked DNS answers. A forwarding proxy would resolve it again.
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(REMOTE_IMAGE_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(addresses))
            .build()
            .ok()?;
        if !enabled.load(Ordering::Relaxed) {
            return None;
        }
        let response = client.get(url.clone()).header("Accept", "image/*").send().ok()?;
        match response.status().as_u16() {
            301 | 302 | 303 | 307 | 308 if hop < REMOTE_IMAGE_REDIRECTS => {
                let location = response.headers().get(reqwest::header::LOCATION)?.to_str().ok()?;
                url = remote_image_redirect(&url, location)?;
            }
            200..=299 => return read_remote_image(response.content_length(), response, max_bytes),
            _ => return None,
        }
    }
    None
}

fn read_remote_image(length: Option<u64>, body: impl Read, max_bytes: usize) -> Option<(Vec<u8>, &'static str)> {
    if length.is_some_and(|length| length > max_bytes as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    body.take(max_bytes as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    let ext = image_ext_from_bytes(&bytes)?;
    Some((bytes, ext))
}

#[cfg(test)]
mod remote_image_tests {
    use super::*;

    #[test]
    fn only_https_image_urls_without_credentials_are_accepted() {
        for invalid in [
            "http://example.com/a.png", "ftp://example.com/a.png", "javascript:alert(1)",
            "https://user:pass@example.com/a.png", "https://exam\nple.com/a.png",
            "https://localhost./a.png", "https://host.localhost/a.png",
            "https://printer.local/a.png", "https://api.internal/a.png",
        ] {
            assert!(normalize_remote_img_url(invalid).is_none(), "{invalid}");
        }
        for valid in ["https://example.com/a.png", "HTTPS://example.com/a.png", "//example.com/a.png"] {
            assert_eq!(normalize_remote_img_url(valid).unwrap().as_str(), "https://example.com/a.png");
        }
    }

    #[test]
    fn private_and_reserved_addresses_are_rejected_including_mapped_addresses() {
        for invalid in [
            "127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.1.1", "169.254.169.254",
            "0.0.0.0", "0.1.2.3", "100.64.0.1", "100.127.255.255", "192.0.2.1",
            "198.51.100.1", "203.0.113.1", "224.0.0.1", "240.0.0.1", "255.255.255.255",
            "::", "::1", "fe80::1", "fc00::1", "fd00::1", "ff02::1", "2001:db8::1",
            "3fff::1", "2002:7f00:1::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
            "::ffff:100.64.0.1", "::ffff:192.0.2.1",
        ] {
            assert!(is_forbidden_ip(invalid.parse().unwrap()), "{invalid}");
        }
        for valid in [
            "93.184.216.34", "100.63.255.255", "100.128.0.0", "2606:2800:220:1::1",
            "198.18.0.1", "198.19.255.254", "::ffff:93.184.216.34", "::ffff:198.18.0.1",
        ] {
            assert!(!is_forbidden_ip(valid.parse().unwrap()), "{valid}");
        }
    }

    #[test]
    fn redirects_recheck_scheme_and_destination_before_connecting() {
        let url = normalize_remote_img_url("https://93.184.216.34:8443/a.png").unwrap();
        let next = remote_image_redirect(&url, "/b.png").unwrap();
        assert_eq!(next.as_str(), "https://93.184.216.34:8443/b.png");
        assert_eq!(validate_remote_url_and_resolve(&next).unwrap().0, ["93.184.216.34:8443".parse().unwrap()]);
        assert!(remote_image_redirect(&url, "http://93.184.216.34/a.png").is_none());
        for target in ["https://127.0.0.1/a.png", "//[::ffff:127.0.0.1]/a.png", "https://2130706433/a.png"] {
            let next = remote_image_redirect(&url, target).unwrap();
            assert!(validate_remote_url_and_resolve(&next).is_none());
        }
        assert!(fetch_remote_image(
            normalize_remote_img_url("https://127.0.0.1/a.png").unwrap(),
            1024,
            &AtomicBool::new(true),
        ).is_none());
    }

    #[test]
    fn dns_rejects_mixed_answers_and_uses_the_checked_addresses_for_connection() {
        use reqwest::dns::Resolve;
        let public = "93.184.216.34:443".parse().unwrap();
        let private = "192.168.0.9:443".parse().unwrap();
        assert!(ValidatedImageAddresses::new(Vec::new()).is_none());
        assert!(ValidatedImageAddresses::new(vec![public, private]).is_none());
        let resolver = ValidatedImageAddresses::new(vec![public]).unwrap();
        let addresses = tauri::async_runtime::block_on(resolver.resolve("example.com".parse().unwrap())).unwrap();
        assert_eq!(addresses.collect::<Vec<_>>(), [public]);
    }

    #[test]
    fn streaming_limit_works_with_or_without_content_length() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        assert_eq!(read_remote_image(None, png.as_slice(), png.len()), Some((png.clone(), "png")));
        assert!(read_remote_image(None, png.as_slice(), png.len() - 1).is_none());
        assert!(read_remote_image(Some(png.len() as u64), png.as_slice(), png.len() - 1).is_none());
        assert!(read_remote_image(None, "not an image".as_bytes(), 100).is_none());
    }

    #[test]
    fn disabled_or_disallowed_downloads_leave_the_original_html() {
        let html = r#"<p>Text<img src="https://example.com/photo.png"><img src="//example.net/image.png"><img src="http://example.org/icon.png"></p>"#;
        assert_eq!(localize_remote_images(html, None, &mut PendingAttachments::default(), 1024, &AtomicBool::new(false)), html);
        let html = r#"<img src="https://127.0.0.1/photo.png"><img src="http://example.org/icon.png">"#;
        assert_eq!(localize_remote_images(html, None, &mut PendingAttachments::default(), 1024, &AtomicBool::new(true)), html);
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

fn resolve_local_image_src_path(src: &str) -> Option<std::path::PathBuf> {
    let is_local = src.starts_with("file://")
        || (src.len() > 2
            && src.chars().nth(1) == Some(':')
            && (src.chars().nth(2) == Some('\\') || src.chars().nth(2) == Some('/')));
    if !is_local {
        return None;
    }

    let path_str = if src.starts_with("file://") {
        let raw_path = src.trim_start_matches("file://");
        if raw_path.starts_with('/') && raw_path.chars().nth(2) == Some(':') {
            &raw_path[1..]
        } else {
            raw_path
        }
    } else {
        src
    };

    let decoded_path = decode(path_str)
        .map(|p| p.into_owned())
        .unwrap_or(path_str.to_string());
    let clean_path = decoded_path
        .split('?')
        .next()
        .unwrap_or(&decoded_path)
        .split('#')
        .next()
        .unwrap_or(&decoded_path);
    let path = std::path::Path::new(clean_path);
    if !path.exists() {
        return None;
    }

    Some(path.to_path_buf())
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

    if let Some(path) = resolve_local_image_src_path(value) {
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

    if let Some(path) = resolve_local_image_src_path(value) {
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

/// Normalize line endings only; keep leading/trailing spaces and tabs (#97).
pub fn normalize_clipboard_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn is_whitespace_only(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_whitespace())
}

fn has_edge_whitespace(text: &str) -> bool {
    let normalized = normalize_clipboard_line_endings(text);
    !normalized.is_empty() && normalized != normalized.trim()
}

fn preserve_html_text_whitespace(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if is_whitespace_only(text) {
        normalize_clipboard_line_endings(text)
    } else {
        text.trim().to_string()
    }
}

/// Render spaces/tabs visibly in list previews without changing stored content.
pub fn visible_whitespace_preview(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' ' => '·',
            '\t' => '→',
            other => other,
        })
        .collect()
}

fn collapse_preview_whitespace(text: &str) -> String {
    static WHITESPACE_RE: OnceLock<Regex> = OnceLock::new();

    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', " ");
    WHITESPACE_RE
        .get_or_init(|| Regex::new(r"\s+").unwrap())
        .replace_all(&normalized, " ")
        .trim()
        .to_string()
}

pub fn build_clipboard_text_fingerprint(
    content_type: &str,
    content: &str,
    html_content: Option<&str>,
) -> String {
    match content_type {
        "rich_text" => {
            collapse_preview_whitespace(&derive_rich_text_content(content, html_content))
        }
        "text" | "code" | "url" => {
            collapse_preview_whitespace(&normalize_clipboard_plain_text(content))
        }
        _ => String::new(),
    }
}

fn collapse_line_whitespace(text: &str) -> String {
    if is_whitespace_only(text) {
        return text.to_string();
    }

    static WHITESPACE_RE: OnceLock<Regex> = OnceLock::new();

    // Collapse runs of whitespace within the line; keep leading/trailing (#97).
    WHITESPACE_RE
        .get_or_init(|| Regex::new(r"[^\S\r\n]+").unwrap())
        .replace_all(text, " ")
        .to_string()
}

fn normalize_plain_text_layout(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();

    for raw_line in normalized.lines() {
        let line = collapse_line_whitespace(raw_line);
        if line.is_empty() {
            if !lines
                .last()
                .map(|last: &String| last.is_empty())
                .unwrap_or(false)
            {
                lines.push(String::new());
            }
        } else {
            lines.push(line);
        }
    }

    let start = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map(|idx| idx + 1)
        .unwrap_or(start);

    lines[start..end].join("\n")
}

fn decode_basic_html_entities(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn is_office_style_definition_text(text: &str) -> bool {
    static OFFICE_STYLE_SIGNAL_RE: OnceLock<Regex> = OnceLock::new();

    let normalized = collapse_preview_whitespace(text);
    normalized.len() > 24
        && OFFICE_STYLE_SIGNAL_RE
            .get_or_init(|| {
                Regex::new(
                    r"(?is)(/\*\s*style definitions\s*\*/|mso-style-name|mso-style-noshow|mso-style-priority|mso-padding-alt|mso-para-margin|table\.mso|mso-|microsoftinternetexplorer\d*|documentnotspecified|wps office|office word|msonormal|mso normal|normal\s+\d+\s+false)"
                )
                .unwrap()
            })
            .is_match(&normalized)
}

fn strip_leading_office_metadata_text(text: &str) -> String {
    static OFFICE_METADATA_PREFIX_RE: OnceLock<Regex> = OnceLock::new();

    let normalized = normalize_plain_text_layout(text);
    if normalized.is_empty() {
        return normalized;
    }

    // Strip CF_HTML header if present in this context
    let stripped_header = normalize_clipboard_plain_text(&normalized);
    if stripped_header.is_empty() {
        return String::new();
    }

    let lower = stripped_header.to_ascii_lowercase();
    if !(lower.contains("microsoftinternetexplorer") || lower.contains("documentnotspecified")) {
        return stripped_header;
    }

    let stripped = OFFICE_METADATA_PREFIX_RE
        .get_or_init(|| {
            Regex::new(
                r"(?is)^\s*(?:(?:\d+|false|true|[a-z]{2}(?:-[a-z]{2})?|x-none|normal|documentnotspecified|microsoftinternetexplorer\d*|[\d.]+(?:pt|px|磅))\s+)+"
            )
            .unwrap()
        })
        .replace(&stripped_header, "")
        .trim()
        .to_string();

    if stripped.is_empty() {
        stripped_header
    } else {
        stripped
    }
}

fn extract_renderable_html_region(html: &str) -> String {
    static BODY_RE: OnceLock<Regex> = OnceLock::new();
    static HEAD_RE: OnceLock<Regex> = OnceLock::new();

    let repaired = repair_html_fragment(html);
    let trimmed = repaired.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(start_idx) = trimmed.find("<!--StartFragment-->") {
        let start = start_idx + "<!--StartFragment-->".len();
        if let Some(end_rel) = trimmed[start..].find("<!--EndFragment-->") {
            return preserve_html_text_whitespace(&trimmed[start..start + end_rel]);
        }
    }

    // Fallback: If it has CF_HTML header but no markers, try to strip the header
    if looks_like_cf_html_header_text(trimmed) {
        let stripped = normalize_clipboard_plain_text(trimmed);
        if !stripped.is_empty() && stripped.len() < trimmed.len() {
            return stripped;
        }
    }

    if let Some(captures) = BODY_RE
        .get_or_init(|| Regex::new(r"(?is)<body\b[^>]*>([\s\S]*?)</body\s*>").unwrap())
        .captures(trimmed)
    {
        if let Some(body) = captures.get(1) {
            return preserve_html_text_whitespace(body.as_str());
        }
    }

    preserve_html_text_whitespace(
        &HEAD_RE
            .get_or_init(|| Regex::new(r"(?is)<head\b[\s\S]*?</head\s*>").unwrap())
            .replace_all(trimmed, " "),
    )
}

pub fn repair_html_fragment(html: &str) -> String {
    static MISSING_LEADING_TAG_RE: OnceLock<Regex> = OnceLock::new();

    let trimmed = html.trim();
    if trimmed.is_empty() || trimmed.starts_with('<') {
        return trimmed.to_string();
    }

    let tag_like = MISSING_LEADING_TAG_RE
        .get_or_init(|| {
            Regex::new(
                r"(?is)^(table|tbody|thead|tfoot|tr|td|th|colgroup|col|div|span|p|ul|ol|li|blockquote|pre|h[1-6]|meta|style|img|a)\b[^>]*>"
            )
            .unwrap()
        })
        .is_match(trimmed);

    if tag_like {
        format!("<{}", trimmed)
    } else {
        trimmed.to_string()
    }
}

fn strip_office_preview_noise(text: &str) -> String {
    static OFFICE_STYLE_BLOCK_RE: OnceLock<Regex> = OnceLock::new();
    static OFFICE_XML_BLOCK_RE: OnceLock<Regex> = OnceLock::new();
    static CONDITIONAL_COMMENT_RE: OnceLock<Regex> = OnceLock::new();
    static RENDERABLE_CONTENT_TAG_RE: OnceLock<Regex> = OnceLock::new();

    let mut processed = extract_renderable_html_region(text);
    if processed.is_empty() {
        return processed;
    }
    if processed.trim().is_empty() {
        if is_whitespace_only(&processed) {
            return normalize_clipboard_line_endings(&processed);
        }
        return String::new();
    }

    processed = OFFICE_XML_BLOCK_RE
        .get_or_init(|| Regex::new(r"(?is)<xml\b[\s\S]*?</xml>").unwrap())
        .replace_all(&processed, |caps: &regex::Captures| {
            let block = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
            if is_office_style_definition_text(block) {
                " ".to_string()
            } else {
                block.to_string()
            }
        })
        .into_owned();

    processed = OFFICE_STYLE_BLOCK_RE
        .get_or_init(|| Regex::new(r"(?is)<style\b[\s\S]*?</style>").unwrap())
        .replace_all(&processed, |caps: &regex::Captures| {
            let block = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
            if is_office_style_definition_text(block) {
                " ".to_string()
            } else {
                block.to_string()
            }
        })
        .into_owned();

    processed = CONDITIONAL_COMMENT_RE
        .get_or_init(|| Regex::new(r"(?is)<!--[\s\S]*?-->").unwrap())
        .replace_all(&processed, |caps: &regex::Captures| {
            let block = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
            if is_office_style_definition_text(block) {
                " ".to_string()
            } else {
                block.to_string()
            }
        })
        .into_owned();

    if let Some(renderable_match) = RENDERABLE_CONTENT_TAG_RE
        .get_or_init(|| {
            Regex::new(r"(?is)<(table|p|div|span|img|a|ul|ol|li|blockquote|pre|h[1-6])\b").unwrap()
        })
        .find(&processed)
    {
        let prefix = &processed[..renderable_match.start()];
        if is_office_style_definition_text(prefix) {
            processed = processed[renderable_match.start()..].to_string();
        }
    }

    preserve_html_text_whitespace(&processed)
}

fn looks_like_html_fragment_shallow(text: &str) -> bool {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('<') {
        return true;
    }

    if looks_like_cf_html_header_text(trimmed) {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    [
        "table ", "tbody", "thead", "tfoot", "tr ", "td ", "th ", "col ", "colgroup", "div ",
        "span ", "p ", "meta ", "style ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || (lower.contains("cellpadding=") && lower.contains("cellspacing="))
}

pub(crate) fn looks_like_html_fragment(text: &str) -> bool {
    let repaired = strip_office_preview_noise(text);
    looks_like_html_fragment_shallow(&repaired)
}

fn sanitize_rich_text_plain_text(text: &str) -> String {
    let normalized = normalize_plain_text_layout(text);
    if normalized.is_empty() {
        return normalized;
    }

    let stripped = strip_leading_office_metadata_text(&normalized);
    if is_office_style_definition_text(&collapse_preview_whitespace(&stripped)) {
        String::new()
    } else {
        stripped
    }
}

fn extract_plain_text_from_htmlish(text: &str) -> String {
    static BREAK_TAG_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();

    let repaired = strip_office_preview_noise(text);
    if repaired.is_empty() {
        return String::new();
    }
    let with_breaks = BREAK_TAG_RE
        .get_or_init(|| {
            Regex::new(
                r"(?is)</?(?:br|p|div|li|tr|td|th|table|h[1-6]|section|article|ul|ol)\b[^>]*>",
            )
            .unwrap()
        })
        .replace_all(&repaired, "\n");
    let without_tags = TAG_RE
        .get_or_init(|| Regex::new(r"(?is)<[^>]+>").unwrap())
        .replace_all(with_breaks.as_ref(), " ");
    let collapsed = normalize_plain_text_layout(&decode_basic_html_entities(without_tags.as_ref()));
    let cleaned = strip_leading_office_metadata_text(&collapsed);
    if cleaned.is_empty() {
        return String::new();
    }
    if is_office_style_definition_text(&collapse_preview_whitespace(&cleaned)) {
        String::new()
    } else if is_whitespace_only(&cleaned) {
        cleaned
    } else {
        cleaned.trim().to_string()
    }
}

fn looks_like_obsidian_callout_markdown(text: &str) -> bool {
    static OBSIDIAN_CALLOUT_RE: OnceLock<Regex> = OnceLock::new();

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let first_non_empty = normalized
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");

    OBSIDIAN_CALLOUT_RE
        .get_or_init(|| Regex::new(r"(?i)^>\s*\[\![a-z0-9_-]+\](?:[+-])?(?:\s+.+)?$").unwrap())
        .is_match(first_non_empty)
}

fn build_app_haystack(source_app: &str, source_app_path: Option<&str>) -> String {
    let mut haystack = source_app.to_ascii_lowercase();
    if let Some(path) = source_app_path {
        if !haystack.is_empty() {
            haystack.push(' ');
        }
        haystack.push_str(&path.to_ascii_lowercase());
    }
    haystack
}

pub fn app_likely_spreadsheet(source_app: &str, source_app_path: Option<&str>) -> bool {
    let haystack = build_app_haystack(source_app, source_app_path);
    [
        "excel",
        "calc",
        "et",
        "sheet",
        "spreadsheet",
        "numbers",
        "wpssheet",
        "wps表格",
    ]
    .iter()
    .any(|needle| haystack.contains(needle))
}

pub fn app_likely_word_processor(source_app: &str, source_app_path: Option<&str>) -> bool {
    if app_likely_spreadsheet(source_app, source_app_path) {
        return false;
    }

    let haystack = build_app_haystack(source_app, source_app_path);
    [
        "wps",
        "winword",
        "microsoft word",
        "word",
        "writer",
        "pages",
        "textedit",
        "libreoffice",
        "soffice",
    ]
    .iter()
    .any(|needle| haystack.contains(needle))
}

pub fn html_has_renderable_rich_body(html: &str) -> bool {
    let plain = extract_plain_text_from_htmlish(html);
    let collapsed = collapse_preview_whitespace(&plain);
    !collapsed.is_empty() && !is_office_style_definition_text(&collapsed)
}

pub fn should_attach_rich_image_fallback_on_capture(
    _source_app: &str,
    _source_app_path: Option<&str>,
) -> bool {
    // Preview-only marker; paste path omits clipboard PNG for word processors.
    true
}

fn source_app_likely_formats_rich_text(source_app: &str, source_app_path: Option<&str>) -> bool {
    let haystack = build_app_haystack(source_app, source_app_path);

    [
        "wps",
        "winword",
        "word",
        "excel",
        "powerpoint",
        "onenote",
        "outlook",
        "soffice",
        "libreoffice",
        "writer",
        "calc",
        "impress",
    ]
    .iter()
    .any(|needle| haystack.contains(needle))
}

fn plain_text_has_rich_html_signals(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();

    lower.contains("<!--startfragment-->")
        || lower.contains("<!--endfragment-->")
        || lower.contains("<html")
        || lower.contains("<body")
        || lower.contains("<meta")
        || lower.contains("<style")
        || lower.contains("mso-")
        || lower.contains("documentnotspecified")
        || lower.contains("microsoftinternetexplorer")
        || lower.contains("class=mso")
        || lower.contains("class=\"mso")
        || lower.contains("cellpadding=")
        || lower.contains("cellspacing=")
}

pub fn looks_like_cf_html_header_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("version:0.9")
        || (lower.contains("starthtml:") && lower.contains("startfragment:"))
}

pub fn normalize_clipboard_plain_text(text: &str) -> String {
    static INLINE_CF_HTML_HEADER_RE: OnceLock<Regex> = OnceLock::new();

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if !looks_like_cf_html_header_text(&normalized) {
        return normalized;
    }

    // Try parsing as CF_HTML first to get any legitimate fragments. Parse the
    // original text: the header's byte offsets count its CRLFs.
    if let Some(html) = parse_cf_html(text.as_bytes()) {
        let plain = extract_plain_text_from_htmlish(&html);
        if !plain.trim().is_empty() {
            return plain;
        }
    }

    // Aggressively strip header metadata lines if present
    let mut lines = normalized.lines();
    let mut cleaned_lines = Vec::new();
    let mut in_header = true;

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if in_header {
            let lower = trimmed.to_lowercase();
            let is_header_key = lower.starts_with("version:")
                || lower.starts_with("starthtml:")
                || lower.starts_with("endhtml:")
                || lower.starts_with("startfragment:")
                || lower.starts_with("endfragment:")
                || lower.starts_with("sourceurl:");

            if is_header_key || trimmed.is_empty() {
                continue;
            }
            // First line that doesn't look like a header key ends the header
            in_header = false;
        }
        cleaned_lines.push(line);
    }

    let result = cleaned_lines.join("\n").trim().to_string();
    if !result.is_empty() && result != normalized {
        if looks_like_html_fragment(&result) {
            let plain = extract_plain_text_from_htmlish(&result);
            if !plain.trim().is_empty() {
                return plain;
            }
        }
        return result;
    }

    let stripped_inline = INLINE_CF_HTML_HEADER_RE
        .get_or_init(|| {
            Regex::new(
                r"(?is)\b(?:version:\s*[^\s]+|starthtml:\s*\d+|endhtml:\s*\d+|startfragment:\s*\d+|endfragment:\s*\d+|sourceurl:\s*\S+)",
            )
            .unwrap()
        })
        .replace_all(&normalized, " ");
    let inline_result = normalize_plain_text_layout(stripped_inline.as_ref())
        .trim()
        .to_string();

    if inline_result.is_empty() {
        return normalized;
    }

    if looks_like_html_fragment(&inline_result) {
        let plain = extract_plain_text_from_htmlish(&inline_result);
        if !plain.trim().is_empty() {
            return plain;
        }
    }

    inline_result
}

pub fn infer_rich_html_from_plain_text(
    text: &str,
    source_app: &str,
    source_app_path: Option<&str>,
) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Untrimmed: the header's byte offsets count from the start of the text.
    let html = parse_cf_html(text.as_bytes())?;
    let plain_text = extract_plain_text_from_htmlish(&html);
    if plain_text.is_empty() {
        return None;
    }

    let normalized_source = collapse_preview_whitespace(trimmed);
    let normalized_plain = collapse_preview_whitespace(&plain_text);
    let materially_differs = normalized_source != normalized_plain;

    if plain_text_has_rich_html_signals(trimmed)
        || (source_app_likely_formats_rich_text(source_app, source_app_path) && materially_differs)
    {
        return Some(html);
    }

    None
}

pub struct ResolvedClipboardCapture {
    pub text: String,
    pub html: Option<String>,
}

/// Build capturable text/html from platform clipboard fragments (WPS/Office often omit plain text).
pub fn resolve_clipboard_text_capture(
    raw_text: Option<&str>,
    raw_html: Option<&str>,
    rtf_html: Option<String>,
    rich_text_enabled: bool,
    source_app: &str,
    source_app_path: Option<&str>,
) -> Option<ResolvedClipboardCapture> {
    let mut text = raw_text.unwrap_or("").to_string();
    let mut html = raw_html
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.to_string());

    if html.is_none() {
        html = rtf_html.filter(|value| !value.trim().is_empty());
    }

    if rich_text_enabled && html.is_none() && !text.is_empty() {
        html = infer_rich_html_from_plain_text(&text, source_app, source_app_path);
    }

    if text.is_empty() {
        if let Some(ref html_value) = html {
            let derived = derive_rich_text_content("", Some(html_value));
            if !derived.is_empty() || is_whitespace_only(&derived) {
                text = derived;
            }
        }
    }

    if text.is_empty() && html.is_none() {
        return None;
    }

    if text.is_empty() {
        if let Some(ref html_value) = html {
            text = derive_rich_text_content("", Some(html_value));
        }
    }

    Some(ResolvedClipboardCapture { text, html })
}

/// HTML that carries only pictures and no text, like the `<img src>` browsers
/// put next to the bitmap when copying an image. Taken as rich text, that copy
/// was saved as a lone space and showed as "·" instead of the image.
pub fn html_is_image_only(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<img")
        && derive_rich_text_content("", Some(html)).trim().is_empty()
}

pub fn derive_rich_text_content(content: &str, html_content: Option<&str>) -> String {
    let line_plain = normalize_clipboard_line_endings(content);
    if looks_like_obsidian_callout_markdown(&line_plain) {
        return line_plain;
    }

    // Prefer clipboard plain text when present — including whitespace-only (#97).
    if !line_plain.is_empty()
        && !looks_like_cf_html_header_text(&line_plain)
        && !looks_like_html_fragment(&line_plain)
    {
        let lower = line_plain.to_ascii_lowercase();
        let needs_office_strip =
            lower.contains("microsoftinternetexplorer") || lower.contains("documentnotspecified");
        if !needs_office_strip {
            let candidate = line_plain.clone();
            if is_whitespace_only(&line_plain) || !candidate.is_empty() {
                if !is_office_style_definition_text(&collapse_preview_whitespace(&candidate)) {
                    return candidate;
                }
            }
        }
    }

    let html_text = html_content
        .map(extract_plain_text_from_htmlish)
        .filter(|text| !text.is_empty());
    if let Some(text) = html_text {
        return text;
    }

    if looks_like_html_fragment(content) {
        let content_text = extract_plain_text_from_htmlish(content);
        if !content_text.is_empty() {
            return content_text;
        }
    }

    sanitize_rich_text_plain_text(content)
}

pub fn build_entry_preview(
    content_type: &str,
    content: &str,
    html_content: Option<&str>,
) -> String {
    if content_type == "image" {
        return "[Image Content]".to_string();
    }

    let line_content = normalize_clipboard_line_endings(content);
    let preview_text = if !matches!(content_type, "rich_text" | "image" | "file" | "video")
        && (is_whitespace_only(&line_content) || has_edge_whitespace(&line_content))
    {
        visible_whitespace_preview(&line_content)
    } else if content_type == "rich_text" {
        let clean_text = derive_rich_text_content(content, html_content);
        let preview = collapse_preview_whitespace(&clean_text);
        let normalized_content = collapse_preview_whitespace(content);

        if clean_text.is_empty()
            || preview.is_empty()
            || (html_content.is_none()
                && looks_like_html_fragment(content)
                && preview == normalized_content)
        {
            if is_whitespace_only(&line_content) {
                visible_whitespace_preview(&line_content)
            } else {
                RICH_TEXT_PREVIEW_FALLBACK.to_string()
            }
        } else if has_edge_whitespace(&clean_text) {
            visible_whitespace_preview(&clean_text)
        } else {
            preview
        }
    } else {
        collapse_preview_whitespace(&normalize_clipboard_plain_text(content))
    };

    if preview_text.chars().count() > TEXT_PREVIEW_MAX_CHARS {
        let preview_text: String = preview_text
            .chars()
            .take(TEXT_PREVIEW_TRUNCATED_CHARS)
            .collect();
        format!("{}...", preview_text)
    } else {
        preview_text
    }
}

pub(crate) fn file_names_match(content: &str, needle_lower: &str) -> bool {
    !needle_lower.is_empty()
        && content.lines().any(|path| {
            path.trim()
                .rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .is_some_and(|name| name.to_lowercase().contains(needle_lower))
        })
}

pub fn entry_matches_search(
    entry: &ClipboardEntry,
    term: &str,
    tag_only: bool,
    note_only: bool,
) -> bool {
    let term = term.trim().to_lowercase();

    if tag_only {
        if term.is_empty() {
            return false;
        }
        return entry.tags.iter().any(|t| t.eq_ignore_ascii_case(&term));
    }

    if note_only {
        let note = entry.note.trim();
        if note.is_empty() {
            return false;
        }
        if term.is_empty() {
            return true;
        }
        return note.to_lowercase().contains(&term);
    }

    if term.is_empty() {
        return false;
    }

    if entry
        .ocr_text
        .as_deref()
        .is_some_and(|text| text.to_lowercase().contains(&term))
    {
        return true;
    }

    if entry.tags.iter().any(|t| t.to_lowercase().contains(&term)) {
        return true;
    }

    if entry.source_app.to_lowercase().contains(&term) {
        return true;
    }

    if entry.note.to_lowercase().contains(&term) {
        return true;
    }

    if matches!(entry.content_type.as_str(), "file" | "video") {
        return file_names_match(&entry.content, &term);
    }

    is_text_type(&entry.content_type)
        && (entry.content.to_lowercase().contains(&term)
            || entry.preview.to_lowercase().contains(&term)
            || (entry.content_type == "rich_text" && entry.preview.trim().is_empty()
                && derive_rich_text_content(&entry.content, entry.html_content.as_deref()).to_lowercase().contains(&term)))
}

pub fn rtf_bytes_from_named_formats(
    formats: &[crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat],
) -> Option<Vec<u8>> {
    formats.iter().find_map(|format| {
        let name = format.name.to_ascii_lowercase();
        if name.contains("rtf") || name == "rich text format" || name == "public.rtf" {
            if format.data.is_empty() {
                None
            } else {
                Some(format.data.clone())
            }
        } else {
            None
        }
    })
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

pub fn attach_rich_named_formats(
    html: &str,
    formats: &[crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat],
) -> String {
    let stored: Vec<StoredNamedClipboardFormat> = formats
        .iter()
        .filter(|format| !format.name.trim().is_empty() && !format.data.is_empty())
        .map(|format| StoredNamedClipboardFormat {
            name: format.name.clone(),
            data_base64: general_purpose::STANDARD.encode(&format.data),
        })
        .collect();

    if stored.is_empty() {
        return html.to_string();
    }

    let Ok(payload_json) = serde_json::to_vec(&stored) else {
        return html.to_string();
    };

    let payload = general_purpose::STANDARD.encode(payload_json);
    let mut out = String::with_capacity(
        html.len()
            + RICH_NAMED_FORMATS_PREFIX.len()
            + RICH_NAMED_FORMATS_SUFFIX.len()
            + payload.len()
            + 1,
    );
    out.push_str(html.trim_end());
    out.push('\n');
    out.push_str(RICH_NAMED_FORMATS_PREFIX);
    out.push_str(&payload);
    out.push_str(RICH_NAMED_FORMATS_SUFFIX);
    out
}

pub fn split_rich_html_and_named_formats(
    html: &str,
) -> (
    String,
    Vec<crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat>,
) {
    if let Some(start) = html.rfind(RICH_NAMED_FORMATS_PREFIX) {
        let marker_start = start + RICH_NAMED_FORMATS_PREFIX.len();
        if let Some(end_rel) = html[marker_start..].find(RICH_NAMED_FORMATS_SUFFIX) {
            let marker_end = marker_start + end_rel;
            let payload = html[marker_start..marker_end].trim();

            let decoded = general_purpose::STANDARD.decode(payload);
            let parsed = decoded
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Vec<StoredNamedClipboardFormat>>(&bytes).ok())
                .map(|items| {
                    items
                        .into_iter()
                        .filter_map(|item| {
                            let data = general_purpose::STANDARD.decode(item.data_base64).ok()?;
                            if item.name.trim().is_empty() || data.is_empty() {
                                return None;
                            }
                            Some(
                                crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat {
                                    name: item.name,
                                    data,
                                },
                            )
                        })
                        .collect::<Vec<_>>()
                });

            if let Some(formats) = parsed {
                let mut cleaned = String::with_capacity(html.len());
                cleaned.push_str(&html[..start]);
                cleaned.push_str(&html[marker_end + RICH_NAMED_FORMATS_SUFFIX.len()..]);
                return (cleaned.trim().to_string(), formats);
            }
        }
    }
    (html.to_string(), Vec::new())
}

fn strip_cf_html_fragment_markers(html: &str) -> String {
    html.replace("<!--StartFragment-->", "")
        .replace("<!--EndFragment-->", "")
        .replace("<!-- start fragment -->", "")
        .replace("<!-- end fragment -->", "")
}

fn table_row_has_visible_content(row_html: &str) -> bool {
    static CELL_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();

    let cell_re = CELL_RE.get_or_init(|| Regex::new(r"(?is)<t[dh]\b[^>]*>(.*?)</t[dh]>").unwrap());
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?is)<[^>]+>").unwrap());

    cell_re.captures_iter(row_html).any(|cap| {
        let raw = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
        let decoded = decode_basic_html_entities(tag_re.replace_all(raw, " ").as_ref());
        !decoded.trim().is_empty()
    })
}

/// Remove the empty rows Excel appends to a whole-column copy, and CF_HTML
/// fragment markers, before clipboard paste (#122).
pub fn sanitize_tabular_html_for_paste(html: &str) -> String {
    let lowered = html.to_ascii_lowercase();
    if !lowered.contains("<tr") {
        return strip_cf_html_fragment_markers(html).trim().to_string();
    }

    static TR_RE: OnceLock<Regex> = OnceLock::new();
    let tr_re = TR_RE.get_or_init(|| Regex::new(r"(?is)<tr\b[^>]*>.*?</tr>").unwrap());

    let stripped = strip_cf_html_fragment_markers(html);
    // Only rows after the last filled one go: empty rows inside the copied
    // range are the user's data, and dropping them shifts everything below.
    let rows: Vec<_> = tr_re.find_iter(&stripped).collect();
    let last_filled = rows
        .iter()
        .rposition(|row| table_row_has_visible_content(row.as_str()));
    let mut sanitized = String::with_capacity(stripped.len());
    let mut copied_up_to = 0;
    for (index, row) in rows.iter().enumerate() {
        if last_filled.is_some_and(|last| index <= last) {
            continue;
        }
        sanitized.push_str(&stripped[copied_up_to..row.start()]);
        copied_up_to = row.end();
    }
    sanitized.push_str(&stripped[copied_up_to..]);

    sanitized.trim().to_string()
}

/// Build plain text that matches sanitized table rows for CF_UNICODETEXT/HTML pairing.
pub fn plain_text_from_tabular_html(html: &str) -> Option<String> {
    if !html.to_ascii_lowercase().contains("<tr") {
        return None;
    }

    static TR_RE: OnceLock<Regex> = OnceLock::new();
    static CELL_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();

    let tr_re = TR_RE.get_or_init(|| Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr>").unwrap());
    let cell_re = CELL_RE.get_or_init(|| Regex::new(r"(?is)<t[dh]\b[^>]*>(.*?)</t[dh]>").unwrap());
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?is)<[^>]+>").unwrap());

    let mut rows = Vec::new();
    for cap in tr_re.captures_iter(html) {
        let row_inner = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
        let cells: Vec<String> = cell_re
            .captures_iter(row_inner)
            .map(|cell_cap| {
                let raw = cell_cap.get(1).map(|m| m.as_str()).unwrap_or_default();
                let decoded = decode_basic_html_entities(tag_re.replace_all(raw, " ").as_ref());
                collapse_line_whitespace(&decoded)
            })
            .collect();
        if cells.is_empty() {
            continue;
        }
        rows.push(cells.join("\t"));
    }

    if rows.is_empty() {
        return None;
    }

    Some(rows.join("\r\n"))
}

/// Spaces or tabs at the ends would be lost in HTML (#97). Line breaks at the
/// ends don't count: copies from Excel and Word end with one.
pub fn plain_text_requires_exact_paste(text: &str) -> bool {
    let normalized = normalize_clipboard_line_endings(text);
    is_whitespace_only(&normalized) || has_edge_whitespace(normalized.trim_matches('\n'))
}

/// Paste `text` exactly instead of its HTML. Never for a table: the HTML has
/// the cells (an empty last cell leaves a tab at the end of the text), and
/// swapping it for plain text dropped the formatting.
pub fn rich_paste_needs_exact_text(text: &str, html: &str) -> bool {
    !html.to_ascii_lowercase().contains("<tr") && plain_text_requires_exact_paste(text)
}

fn escape_html_for_paste(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// HTML fragment that keeps leading/trailing spaces/tabs when target app prefers HTML paste (#97).
pub fn build_exact_paste_html(plain: &str) -> String {
    format!(
        "<html><body><!--StartFragment--><span style=\"white-space:pre-wrap;\">{}</span><!--EndFragment--></body></html>",
        escape_html_for_paste(plain)
    )
}

pub fn normalize_plain_text_for_clipboard_paste(text: &str) -> String {
    let normalized = normalize_clipboard_line_endings(text);
    {
        normalized
    }
}

/// Wrap an HTML fragment in the Windows CF_HTML envelope expected by Office apps.
pub fn encode_cf_html(fragment: &str) -> String {
    let h_version = "Version:0.9";
    let h_start_html = "\r\nStartHTML:";
    let h_end_html = "\r\nEndHTML:";
    let h_start_frag = "\r\nStartFragment:";
    let h_end_frag = "\r\nEndFragment:";
    let c_start_frag = "\r\n<html>\r\n<body>\r\n<!--StartFragment-->\r\n";
    let c_end_frag = "\r\n<!--EndFragment-->\r\n</body>\r\n</html>";
    let h_len = h_version.len()
        + h_start_html.len()
        + 10
        + h_end_html.len()
        + 10
        + h_start_frag.len()
        + 10
        + h_end_frag.len()
        + 10;
    let n_start_html = h_len + 2;
    let n_start_frag = h_len + c_start_frag.len();
    let n_end_frag = n_start_frag + fragment.len();
    let n_end_html = n_end_frag + c_end_frag.len();
    format!(
        "{h_version}{h_start_html}{n_start_html:010}{h_end_html}{n_end_html:010}{h_start_frag}{n_start_frag:010}{h_end_frag}{n_end_frag:010}{c_start_frag}{fragment}{c_end_frag}"
    )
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

pub fn truncate_entry_for_ui(mut entry: ClipboardEntry) -> ClipboardEntry {
    if (entry.content_type == "text"
        || entry.content_type == "code"
        || entry.content_type == "url"
        || entry.content_type == "rich_text")
        && entry.content.chars().count() > 2000
    {
        entry.content = format!(
            "{}... [Truncated for speed]",
            entry.content.chars().take(2000).collect::<String>()
        );
    }

    // Also truncate HTML content up to a certain point for UI preview
    if let Some(ref html) = entry.html_content {
        if html.chars().count() > HTML_PREVIEW_MAX_CHARS {
            entry.html_content = truncate_html_for_preview(html);
        }
    }

    entry
}

pub fn truncate_html_for_preview(html: &str) -> Option<String> {
    let repaired = repair_html_fragment(html);
    if repaired.trim().is_empty() {
        return None;
    }

    let (without_named_formats, named_formats) = split_rich_html_and_named_formats(&repaired);
    let (clean_html, image_fallback) = split_rich_html_and_image_fallback(&without_named_formats);
    let renderable_html = strip_office_preview_noise(&clean_html);
    let cleaned_repaired = repair_html_fragment(if renderable_html.trim().is_empty() {
        &clean_html
    } else {
        &renderable_html
    });
    let reattach_preview_metadata = |html: String| {
        let with_image = if let Some(payload) = image_fallback.as_deref() {
            attach_rich_image_fallback(&html, payload)
        } else {
            html
        };
        if named_formats.is_empty() {
            with_image
        } else {
            attach_rich_named_formats(&with_image, &named_formats)
        }
    };

    if cleaned_repaired.chars().count() <= HTML_PREVIEW_MAX_CHARS {
        return Some(reattach_preview_metadata(cleaned_repaired));
    }

    let trimmed = cleaned_repaired.trim();
    let lower = trimmed.to_ascii_lowercase();

    // Strategy 1: Table-based HTML — truncate by rows
    let table_pos = lower.find("<table");
    let tr_pos = lower.find("<tr");
    let start_pos = match (table_pos, tr_pos) {
        (Some(t), Some(r)) => Some(std::cmp::min(t, r)),
        (Some(t), None) => Some(t),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    };

    if let Some(start) = start_pos {
        let slice = &trimmed[start..];
        let lower_slice = &lower[start..];
        let mut end_rel = 0usize;
        let mut rows = 0usize;
        let mut search_idx = 0usize;

        while rows < HTML_PREVIEW_MAX_ROWS {
            if let Some(pos) = lower_slice[search_idx..].find("</tr") {
                let close_start = search_idx + pos;
                let close_end = lower_slice[close_start..]
                    .find('>')
                    .map(|p| close_start + p + 1)
                    .unwrap_or(close_start + 4);
                end_rel = close_end;
                rows += 1;
                search_idx = close_end;
            } else {
                break;
            }
        }

        if end_rel == 0 {
            return Some(reattach_preview_metadata(slice.to_string()));
        }

        let mut out = slice[..end_rel].to_string();
        if lower_slice.starts_with("<tr") {
            out = format!(
                "<table style=\"border-collapse: collapse; min-width: 100%;\">{}</table>",
                out
            );
        } else if lower_slice.starts_with("<table") {
            if !out.to_ascii_lowercase().contains("</table") {
                out.push_str("</table>");
            }
        }

        return Some(reattach_preview_metadata(out));
    }

    // Strategy 2: Generic HTML — truncate at a safe tag boundary
    // Find the last '>' before the char limit to avoid cutting inside a tag.
    let limit = HTML_PREVIEW_MAX_CHARS;
    let byte_limit = trimmed
        .char_indices()
        .nth(limit)
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let safe_end = trimmed[..byte_limit]
        .rfind('>')
        .map(|p| p + 1)
        .unwrap_or(byte_limit);
    let mut truncated = trimmed[..safe_end].to_string();
    truncated.push_str(HTML_TRUNCATION_SUFFIX);
    Some(reattach_preview_metadata(truncated))
}

#[cfg(test)]
mod tests {
    use super::{
        app_cleanup_policy_matches, apply_cleanup_rules, attach_rich_image_fallback,
        attach_rich_named_formats, build_entry_preview, collapse_preview_whitespace,
        derive_rich_text_content, entry_matches_search, extract_animated_image_data_url_from_html,
        extract_animated_image_data_url_from_text, extract_first_image_data_url_from_html,
        infer_rich_html_from_plain_text, normalize_clipboard_line_endings,
        normalize_clipboard_plain_text, parse_app_cleanup_policies, parse_cf_html,
        html_is_image_only, parse_cleanup_rules, plain_text_from_tabular_html, sanitize_tabular_html_for_paste,
        split_rich_html_and_image_fallback, split_rich_html_and_named_formats,
        truncate_html_for_preview, visible_whitespace_preview, AppCleanupPolicy, CleanupAction,
        HTML_TRUNCATION_SUFFIX,
    };
    use crate::domain::models::ClipboardEntry;
    use base64::Engine;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sample_entry(content_type: &str, content: &str, preview: &str) -> ClipboardEntry {
        ClipboardEntry {
            id: 1,
            content_type: content_type.to_string(),
            content: content.to_string(),
            html_content: None,
            source_app: "Notes".to_string(),
            source_app_path: None,
            timestamp: 0,
            created_at: 0,
            last_used_at: 0,
            sort_at: 0,
            preview: preview.to_string(),
            is_pinned: false,
            tags: vec![],
            note: String::new(),
            ocr_text: None,
            ocr_match: false,
            use_count: 0,
            is_external: false,
            pinned_order: 0,
            file_preview_exists: true,
            image_width: None,
            image_height: None,
        }
    }

    fn create_test_png_file(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("dewclip_clip_utils_{}_{}", std::process::id(), unique));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4////fwAJ+wP9KobjigAAAABJRU5ErkJggg==")
            .unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn cleanup_test_path(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    fn file_url_for(path: &Path) -> String {
        let raw = path.to_string_lossy().replace('\\', "/");
        if raw.starts_with('/') {
            format!("file://{}", raw)
        } else {
            format!("file:///{}", raw)
        }
    }

    #[test]
    fn entry_matches_search_uses_preview_not_image_path() {
        let entry = sample_entry(
            "image",
            "/Users/me/Library/clipboard/screenshot-test.png",
            "[Image Content]",
        );

        assert!(!entry_matches_search(&entry, "screenshot", false, false));
        assert!(!entry_matches_search(&entry, "test", false, false));
    }

    #[test]
    fn session_search_matches_file_names_and_skips_parent_paths() {
        let single = sample_entry("file", "/parent-only/REPORT.PDF", "");
        let multiple = sample_entry(
            "file",
            "/parent-only/first.txt\n\n C:\\parent-only\\报告[Final].pdf \r\n",
            "",
        );
        let video = sample_entry("video", "/parent-only/报告.MOV", "");
        assert!(entry_matches_search(&single, "report.pdf", false, false));
        assert!(entry_matches_search(&multiple, "first.txt", false, false));
        assert!(entry_matches_search(&multiple, " 报告[final] ", false, false));
        assert!(entry_matches_search(&video, "报告.mov", false, false));
        for entry in [&single, &multiple, &video] {
            assert!(!entry_matches_search(entry, "parent-only", false, false));
        }
        assert!(!entry_matches_search(&multiple, "first.txt\n报告", false, false));
        assert!(!entry_matches_search(&multiple, "报告", false, true));
        assert!(!entry_matches_search(&video, "报告", true, false));
    }

    #[test]
    fn entry_matches_search_finds_full_text_and_preview() {
        let body = format!("{}hidden", "a".repeat(600));
        let entry = sample_entry("text", &body, "hello world");

        assert!(entry_matches_search(&entry, "hello", false, false));
        assert!(entry_matches_search(&entry, "hidden", false, false));
    }

    #[test]
    fn empty_search_does_not_match_an_image_with_ocr_text() {
        let mut entry = sample_entry("image", "/tmp/image.png", "[Image Content]");
        entry.ocr_text = Some("recognized words".into());
        assert!(!entry_matches_search(&entry, " ", false, false));
        assert!(entry_matches_search(&entry, "recognized", false, false));
    }

    #[test]
    fn entry_matches_search_still_matches_tags_and_source_app() {
        let mut entry = sample_entry("image", "/tmp/a.png", "[Image Content]");
        entry.tags = vec!["work".to_string()];

        assert!(entry_matches_search(&entry, "work", false, false));
        assert!(entry_matches_search(&entry, "notes", false, false));
    }

    #[test]
    fn entry_matches_search_matches_note() {
        let mut entry = sample_entry("image", "/tmp/a.png", "[Image Content]");
        entry.source_app = "Finder".to_string();
        entry.note = "客户跟进纪要".to_string();

        assert!(entry_matches_search(&entry, "跟进", false, false));
        assert!(!entry_matches_search(&entry, "无关词", false, false));
    }

    #[test]
    fn entry_matches_search_tag_only_requires_exact_tag_name() {
        let mut entry = sample_entry("text", "hello", "hello");
        entry.tags = vec!["AI".to_string(), "AI工具".to_string()];

        assert!(entry_matches_search(&entry, "ai", true, false));
        assert!(entry_matches_search(&entry, "AI工具", true, false));
        assert!(!entry_matches_search(&entry, "工具", true, false));
    }

    #[test]
    fn entry_matches_search_note_only_matches_note_field() {
        let mut entry = sample_entry("text", "hello", "hello");
        entry.note = "客户跟进".to_string();
        assert!(entry_matches_search(&entry, "跟进", false, true));
        assert!(!entry_matches_search(&entry, "跟进", true, false));
    }

    #[test]
    fn entry_matches_search_note_only_empty_term_requires_note() {
        let mut with_note = sample_entry("text", "hello", "hello");
        with_note.note = "todo".to_string();
        let mut without_note = sample_entry("text", "hello", "hello");
        without_note.note.clear();
        assert!(entry_matches_search(&with_note, "", false, true));
        assert!(!entry_matches_search(&without_note, "", false, true));
    }

    #[test]
    fn rich_text_preview_prefers_readable_html_text() {
        let html = "<table><tr><td>Alpha</td><td>Beta</td></tr><tr><td>Gamma</td><td>Delta</td></tr></table>";
        let preview = build_entry_preview("rich_text", "table border=0 cellpadding=0", Some(html));

        assert_eq!(preview, "Alpha Beta Gamma Delta");
    }

    #[test]
    fn rich_text_preview_hides_markup_only_plain_text() {
        let preview = build_entry_preview(
            "rich_text",
            "table border=0 cellpadding=0 cellspacing=0 width=288",
            None,
        );

        assert_eq!(preview, "[Rich Text Content]");
    }

    #[test]
    fn rich_text_preview_strips_office_style_definition_noise() {
        let html = concat!(
            "Normal 0 false false false EN-US ZH-CN X-NONE ",
            "/* Style Definitions */ ",
            "table.MsoNormalTable {mso-style-name:普通表格; mso-style-noshow:yes;} ",
            "<table><tr><td>学院意见</td><td>通过</td></tr></table>"
        );

        let preview = build_entry_preview("rich_text", html, Some(html));

        assert_eq!(preview, "学院意见 通过");
    }

    #[test]
    fn build_entry_preview_preserves_whitespace_only_content() {
        assert_eq!(build_entry_preview("text", "   ", None), "···");
        assert_eq!(build_entry_preview("text", "\t\t", None), "→→");
    }

    #[test]
    fn build_entry_preview_shows_edge_whitespace() {
        assert_eq!(build_entry_preview("text", " test", None), "·test");
        assert_eq!(build_entry_preview("text", "test ", None), "test·");
    }

    #[test]
    fn derive_rich_text_content_prefers_plain_whitespace_over_html() {
        let html = "<html><body>test</body></html>";
        assert_eq!(derive_rich_text_content(" test", Some(html)), " test");
        assert_eq!(derive_rich_text_content("test ", Some(html)), "test ");
        assert_eq!(derive_rich_text_content("test\t", Some(html)), "test\t");
        assert_eq!(derive_rich_text_content("   ", Some(html)), "   ");
    }

    #[test]
    fn resolve_clipboard_capture_preserves_trailing_whitespace() {
        let resolved = super::resolve_clipboard_text_capture(
            Some("copied text  \t"),
            Some("<html><body>copied text</body></html>"),
            None,
            true,
            "Browser",
            None,
        )
        .expect("clipboard text should be capturable");

        assert_eq!(resolved.text, "copied text  \t");
    }

    #[test]
    fn normalize_clipboard_line_endings_preserves_whitespace() {
        assert_eq!(normalize_clipboard_line_endings(" \t\r\n"), " \t\n");
        assert_eq!(normalize_clipboard_line_endings(" test "), " test ");
    }

    #[test]
    fn normalize_plain_text_for_clipboard_paste_preserves_edge_whitespace() {
        assert_eq!(
            super::normalize_plain_text_for_clipboard_paste(" test "),
            " test "
        );
        assert_eq!(
            super::normalize_plain_text_for_clipboard_paste("   "),
            "   "
        );
        assert_eq!(
            super::normalize_plain_text_for_clipboard_paste("\t\t"),
            "\t\t"
        );
    }

    #[test]
    fn derive_rich_text_content_preserves_whitespace_from_html_only() {
        let html = "<html><body>   </body></html>";
        assert_eq!(derive_rich_text_content("", Some(html)), "   ");
    }

    #[test]
    fn calc_text_hash_distinguishes_whitespace_only_content() {
        use crate::database::calc_text_hash;

        assert_ne!(calc_text_hash("   "), calc_text_hash(""));
        assert_ne!(calc_text_hash(" test "), calc_text_hash("test"));
    }

    #[test]
    fn build_exact_paste_html_preserves_edge_whitespace() {
        let html = super::build_exact_paste_html(" test ");
        assert!(html.contains("white-space:pre-wrap"));
        assert!(html.contains(" test "));
    }

    #[test]
    fn plain_text_requires_exact_paste_detects_edge_and_blank_content() {
        assert!(super::plain_text_requires_exact_paste(" test"));
        assert!(super::plain_text_requires_exact_paste("test "));
        assert!(super::plain_text_requires_exact_paste("   "));
        assert!(!super::plain_text_requires_exact_paste("hello world"));
        assert!(super::plain_text_requires_exact_paste("  indented\n"));
        assert!(super::plain_text_requires_exact_paste("\n"));
        // Excel rows and Word paragraphs end with a line break.
        assert!(!super::plain_text_requires_exact_paste("a\tb\r\n"));
        assert!(!super::plain_text_requires_exact_paste("Paragraph\r\n"));
    }

    #[test]
    fn tables_keep_their_html_when_pasted() {
        let row = "<table><tr><td>a</td><td></td></tr></table>";
        assert!(!super::rich_paste_needs_exact_text("a\t\r\n", row));
        assert!(super::rich_paste_needs_exact_text("  code", "<span>  code</span>"));
    }

    #[test]
    fn visible_whitespace_preview_renders_spaces_and_tabs() {
        assert_eq!(visible_whitespace_preview(" a\tb "), "·a→b·");
    }

    #[test]
    fn rich_text_content_prefers_renderable_html_over_wps_plain_text_noise() {
        let text =
            "1 1 1 1 MicrosoftInternetExplorer4 0 2 DocumentNotSpecified 7.8 磅 Normal 0 顶顶顶顶";
        let html = "<html><head><meta charset=\"utf-8\"><style>body{font-family:\"Times New Roman\";}</style></head><body><p>顶顶顶顶</p></body></html>";

        let content = derive_rich_text_content(text, Some(html));

        assert_eq!(content, "顶顶顶顶");
    }

    #[test]
    fn rich_text_preview_ignores_wps_body_metadata_prefix() {
        let html = "<html><body>1 1 1 1 MicrosoftInternetExplorer4 0 2 DocumentNotSpecified 7.8 磅 Normal 0 <span>顶顶顶顶</span></body></html>";

        let preview = build_entry_preview("rich_text", html, Some(html));

        assert_eq!(preview, "顶顶顶顶");
    }

    #[test]
    fn rich_text_content_preserves_obsidian_callout_markdown() {
        let text = "> [!note]- Important\n> Keep the markdown callout syntax";
        let html =
            "<blockquote><p>Important</p><p>Keep the markdown callout syntax</p></blockquote>";

        let content = derive_rich_text_content(text, Some(html));

        assert_eq!(content, text);
    }

    #[test]
    fn resolve_clipboard_text_capture_html_only_payload() {
        let html = "<html><body><p>WPS 内容</p></body></html>";
        let resolved =
            super::resolve_clipboard_text_capture(None, Some(html), None, true, "WPS Office", None)
                .expect("html-only clipboard should be capturable");

        assert_eq!(resolved.text, "WPS 内容");
        assert_eq!(resolved.html.as_deref(), Some(html));
    }

    #[test]
    fn rtf_bytes_from_named_formats_finds_rich_text_format() {
        let formats = vec![
            crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat {
                name: "Rich Text Format".to_string(),
                data: b"{\\rtf1\\ansi test}".to_vec(),
            },
        ];

        assert_eq!(
            super::rtf_bytes_from_named_formats(&formats).as_deref(),
            Some(b"{\\rtf1\\ansi test}" as &[u8])
        );
    }

    #[test]
    fn rich_entries_keep_their_capture_picture_marker() {
        assert!(super::should_attach_rich_image_fallback_on_capture("WPS Office", None));
    }

    #[test]
    fn infer_rich_html_from_plain_text_promotes_wps_table_fragment() {
        let text =
            "table border=0 cellpadding=0 cellspacing=0><tr><td>学院意见</td><td>通过</td></tr>";

        let html = infer_rich_html_from_plain_text(
            text,
            "WPS Office",
            Some("C:\\Program Files\\Kingsoft\\wps.exe"),
        )
        .expect("wps html-ish text should promote to rich html");

        assert!(html.starts_with("<table"));
        assert!(html.contains("<td>学院意见</td>"));
        assert_eq!(
            collapse_preview_whitespace(&derive_rich_text_content(text, Some(&html))),
            "学院意见 通过"
        );
    }

    #[test]
    fn infer_rich_html_from_plain_text_keeps_html_source_from_editor_as_code() {
        let text = "<div class=\"note\">hello</div>";

        let html = infer_rich_html_from_plain_text(
            text,
            "Visual Studio Code",
            Some("C:\\Program Files\\Microsoft VS Code\\Code.exe"),
        );

        assert!(html.is_none());
    }

    #[test]
    fn table_html_preview_keeps_valid_table_markup() {
        let row = "<tr><td>WPS</td><td>Preview</td><td>Cell</td></tr>";
        let html = format!(
            "<table border=0 cellpadding=0 cellspacing=0 style='border-collapse:collapse'>{}</table>",
            row.repeat(120)
        );

        let truncated = truncate_html_for_preview(&html).expect("table preview should exist");

        assert!(truncated.starts_with("<table"));
        assert!(truncated.contains("WPS"));
        assert!(truncated.ends_with("</table>"));
    }

    #[test]
    fn mixed_html_preview_keeps_text_context_instead_of_images_only() {
        let html = format!(
            "<div class='card'><img src='https://example.com/card.jpg' alt='cover' /><h2>巴林牵头 阿拉伯国家在理会试图推动武力破局</h2><p>{}</p></div>",
            "后续描述".repeat(2000)
        );

        let truncated = truncate_html_for_preview(&html).expect("mixed html preview should exist");

        assert!(truncated.contains("<img"));
        assert!(truncated.contains("巴林牵头"));
        assert!(!truncated.starts_with("<div style=\"display:flex;flex-wrap:wrap;gap:4px;\">"));
    }

    #[test]
    fn truncated_html_preview_keeps_rich_image_fallback_marker() {
        let base_html = format!("<div><p>GIF 标题</p><p>{}</p></div>", "内容".repeat(3000));
        let html = attach_rich_image_fallback(
            &base_html,
            "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==",
        );

        let truncated = truncate_html_for_preview(&html).expect("html preview should exist");
        let (cleaned, fallback) = split_rich_html_and_image_fallback(&truncated);

        assert!(cleaned.contains("GIF 标题"));
        assert_eq!(
            fallback.as_deref(),
            Some("data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==")
        );
    }

    #[test]
    fn html_preview_prefers_renderable_body_over_leading_head_noise() {
        let html = format!(
            "<html><head><style>{}</style></head><body><div><p>真正可见的网页内容</p></div></body></html>",
            "x".repeat(7000)
        );

        let truncated = truncate_html_for_preview(&html).expect("html preview should exist");

        assert!(truncated.contains("真正可见的网页内容"));
        assert_ne!(truncated.trim(), HTML_TRUNCATION_SUFFIX);
    }

    #[test]
    fn rich_named_formats_round_trip_without_touching_html() {
        let html = "<table><tr><td>A</td><td>B</td></tr></table>";
        let formats = vec![
            crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat {
                name: "Rich Text Format".to_string(),
                data: b"{\\rtf1\\ansi A\\tab B}".to_vec(),
            },
            crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat {
                name: "Biff8".to_string(),
                data: vec![1, 2, 3, 4],
            },
        ];

        let tagged = attach_rich_named_formats(html, &formats);
        let (cleaned, restored) = split_rich_html_and_named_formats(&tagged);

        assert_eq!(cleaned, html);
        assert_eq!(restored, formats);
    }

    #[test]
    fn rich_named_formats_and_image_fallback_can_coexist() {
        let html = "<table><tr><td>Excel</td></tr></table>";
        let html = attach_rich_image_fallback(html, "data:image/png;base64,AAAA");
        let formats = vec![
            crate::infrastructure::windows_api::win_clipboard::NamedClipboardFormat {
                name: "Biff12".to_string(),
                data: vec![9, 8, 7],
            },
        ];

        let tagged = attach_rich_named_formats(&html, &formats);
        let (without_formats, restored_formats) = split_rich_html_and_named_formats(&tagged);
        let (cleaned, restored_image) = split_rich_html_and_image_fallback(&without_formats);

        assert_eq!(restored_formats, formats);
        assert_eq!(
            restored_image.as_deref(),
            Some("data:image/png;base64,AAAA")
        );
        assert_eq!(cleaned, "<table><tr><td>Excel</td></tr></table>");
    }

    #[test]
    fn browser_image_markup_counts_as_image_only() {
        // What Chrome puts on the clipboard next to the bitmap for "Copy image".
        assert!(html_is_image_only(
            "<meta charset='utf-8'><img src=\"https://example.com/cat.png\" alt=\"\"/>"
        ));
        assert!(!html_is_image_only("<p>caption</p><img src=\"https://example.com/cat.png\">"));
        assert!(!html_is_image_only("<p>no picture</p>"));
    }

    #[test]
    fn sanitize_tabular_html_for_paste_removes_trailing_empty_excel_rows() {
        let html = concat!(
            "<table><tr><td>A</td></tr>",
            "<tr><td></td></tr>",
            "<tr><td>B</td></tr>",
            "<tr><td></td></tr>",
            "<tr><td>&nbsp;</td></tr></table>"
        );

        let sanitized = sanitize_tabular_html_for_paste(html);

        // The blank row between A and B is data; the two after B are padding.
        assert_eq!(
            sanitized,
            "<table><tr><td>A</td></tr><tr><td></td></tr><tr><td>B</td></tr></table>"
        );
        assert_eq!(
            plain_text_from_tabular_html(&sanitized).as_deref(),
            Some("A\r\n\r\nB")
        );
    }

    #[test]
    fn plain_text_from_tabular_html_matches_visible_rows() {
        let html = "<table><tr><td>A</td></tr><tr><td>B</td></tr></table>";

        assert_eq!(
            plain_text_from_tabular_html(html).as_deref(),
            Some("A\r\nB")
        );
    }

    #[test]
    fn extract_animated_image_data_url_from_html_prefers_data_gif() {
        let gif_data_url =
            "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";
        let html = format!(r#"<div><img src="{gif_data_url}" alt="gif" /></div>"#);

        let extracted = extract_animated_image_data_url_from_html(&html);

        assert_eq!(extracted.as_deref(), Some(gif_data_url));
    }

    #[test]
    fn extract_animated_image_data_url_from_html_ignores_static_png() {
        let html = r#"<div><img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA" /></div>"#;

        let extracted = extract_animated_image_data_url_from_html(html);

        assert!(extracted.is_none());
    }

    #[test]
    fn extract_first_image_data_url_from_html_accepts_static_png_data_url() {
        let png_data_url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA";
        let html = format!(r#"<div><img src="{png_data_url}" alt="png" /></div>"#);

        let extracted = extract_first_image_data_url_from_html(&html);

        assert_eq!(extracted.as_deref(), Some(png_data_url));
    }

    #[test]
    fn extract_first_image_data_url_from_html_reads_local_file_url() {
        let path = create_test_png_file("rich_local.png");
        let html = format!(
            r#"<div><img src="{}?v=1#preview" /></div>"#,
            file_url_for(&path)
        );

        let extracted = extract_first_image_data_url_from_html(&html);

        assert!(extracted
            .as_deref()
            .map(|value| value.starts_with("data:image/png;base64,"))
            .unwrap_or(false));

        cleanup_test_path(&path);
    }

    #[test]
    fn extract_animated_image_data_url_from_text_accepts_direct_gif_data_url() {
        let gif_data_url =
            "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";

        let extracted = extract_animated_image_data_url_from_text(gif_data_url);

        assert_eq!(extracted.as_deref(), Some(gif_data_url));
    }

    #[test]
    fn parse_cf_html_repairs_missing_opening_bracket() {
        let raw = b"Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n<!--StartFragment-->table border=0 cellpadding=0 cellspacing=0><tr><td>A</td></tr><!--EndFragment-->";
        let parsed = parse_cf_html(raw).expect("cf_html should parse");

        assert!(parsed.starts_with("<table"));
        assert!(parsed.contains("<td>A</td>"));
    }

    #[test]
    fn parse_cf_html_handles_fragment_offsets_without_line_break_separator() {
        let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000189\r\nStartFragment:0000000141EndFragment:0000000173\r\n<!--StartFragment--><p>Hello</p><!--EndFragment-->";
        let parsed = parse_cf_html(raw)
            .expect("cf_html should parse from markers when offsets are malformed");

        assert!(!parsed.contains("StartHTML:"));
        assert!(!parsed.contains("StartFragment:"));
        assert!(parsed.contains("<p>Hello</p>"));
    }

    #[test]
    fn parse_cf_html_does_not_return_raw_header_when_only_fragment_like_payload_survives() {
        let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000829\r\nStartFragment:0000000141EndFragment:0000000793\r\ntable border=0 cellpadding=0 cellspacing=0><tr><td>A</td></tr>";
        let parsed = parse_cf_html(raw).expect("cf_html should recover fragment-like payload");

        assert!(parsed.starts_with("<table"), "parsed={parsed:?}");
        assert!(parsed.contains("<td>A</td>"));
        assert!(!parsed.contains("Version:0.9"));
        assert!(!parsed.contains("StartHTML:"));
    }

    #[test]
    fn parse_cf_html_offsets_inside_a_character_fall_back_to_markers() {
        // StartFragment points one byte into 你 (and EndFragment into 界).
        let header = "Version:0.9\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
        let start = header.len() + "<!--StartFragment-->".len() + 1;
        let end = start + "你好世界".len() - 2;
        let raw = format!(
            "Version:0.9\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<!--StartFragment-->你好世界<!--EndFragment-->"
        );

        let parsed = parse_cf_html(raw.as_bytes()).expect("markers should still parse");

        assert!(parsed.contains("你好世界"), "parsed={parsed:?}");
    }

    #[test]
    fn normalize_clipboard_plain_text_reads_cf_html_offsets_of_the_crlf_text() {
        // Four CRLFs: offsets read against LF-only text would land inside 好.
        let header = "Version:0.9\r\nSourceURL:about:blank\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
        let start = header.len() + "<!--StartFragment-->".len();
        let end = start + "你好世界".len();
        let text = format!(
            "Version:0.9\r\nSourceURL:about:blank\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<!--StartFragment-->你好世界<!--EndFragment-->"
        );

        assert_eq!(normalize_clipboard_plain_text(&text), "你好世界");
    }

    #[test]
    fn normalize_clipboard_plain_text_strips_cf_html_header_prefix() {
        let text = "Version:0.9 StartHTML:0000000105 EndHTML:0000000829 StartFragment:0000000141 EndFragment:0000000793 ddd";

        let normalized = normalize_clipboard_plain_text(text);

        assert_eq!(normalized, "ddd");
    }

    #[test]
    fn text_preview_drops_cf_html_header_noise_for_plain_text_items() {
        let text = "Version:0.9 StartHTML:0000000105 EndHTML:0000000829 StartFragment:0000000141 EndFragment:0000000793 ddd";

        let preview = build_entry_preview("text", text, None);

        assert_eq!(preview, "ddd");
    }

    #[test]
    fn cleanup_rules_parse_and_apply_replacements() {
        let rules = parse_cleanup_rules(
            r"(?i)token\s*:\s*\S+ => token: [REDACTED]
\b1[3-9]\d{9}\b => [PHONE]",
        );

        let cleaned = apply_cleanup_rules("token: abc123 13812345678", &rules);

        assert_eq!(cleaned.as_deref(), Some("token: [REDACTED] [PHONE]"));
    }

    #[test]
    fn cleanup_rule_marked_ignore_skips_matching_content() {
        // As the settings page writes it; the leftover replacement is unused.
        let rules = parse_cleanup_rules(
            "# label: API keys\n# action: ignore\nsk-[A-Za-z0-9]+ => old\n\n(?i)token => [T]",
        );

        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].1, CleanupAction::Ignore);
        assert_eq!(apply_cleanup_rules("key sk-abc123", &rules), None);
        assert_eq!(
            apply_cleanup_rules("Token here", &rules).as_deref(),
            Some("[T] here")
        );
    }

    #[test]
    fn app_cleanup_policy_parse_filters_disabled_or_unbound_items() {
        let policies = parse_app_cleanup_policies(
            r#"[
                {"id":"1","enabled":true,"appName":"WeChat","contentTypes":["text"]},
                {"id":"2","enabled":false,"appName":"Slack","contentTypes":["text"]},
                {"id":"3","enabled":true,"contentTypes":["text"]}
            ]"#,
        );

        assert_eq!(policies.len(), 1);
        assert_eq!(policies[0].id, "1");
    }

    #[test]
    fn app_cleanup_policy_match_prefers_path_and_respects_content_type() {
        let policy = AppCleanupPolicy {
            id: "1".to_string(),
            enabled: true,
            app_name: "WeChat".to_string(),
            app_path: "C:\\Program Files\\Tencent\\WeChat.exe".to_string(),
            action: "clean".to_string(),
            content_types: vec!["text".to_string(), "url".to_string()],
            cleanup_rules: String::new(),
        };

        assert!(app_cleanup_policy_matches(
            &policy,
            "Different Name",
            Some("C:\\Program Files\\Tencent\\WeChat.exe"),
            "text",
        ));
        assert!(!app_cleanup_policy_matches(
            &policy,
            "WeChat",
            Some("C:\\Program Files\\Tencent\\WeChat.exe"),
            "image",
        ));
    }

    #[test]
    fn app_ignore_policy_covers_every_content_type() {
        // Policies saved by the settings UI carry the text-only default list.
        let policies = parse_app_cleanup_policies(
            r#"[{"id":"1","enabled":true,"appName":"WeChat",
                "appPath":"C:\\Program Files\\Tencent\\WeChat.exe","action":"ignore",
                "contentTypes":["text","code","url","rich_text"],"cleanupRules":""}]"#,
        );
        assert_eq!(policies.len(), 1);
        let path = Some("C:\\Program Files\\Tencent\\WeChat.exe");
        for kind in ["text", "code", "url", "rich_text", "image", "file", "video"] {
            assert!(
                app_cleanup_policy_matches(&policies[0], "WeChat", path, kind),
                "ignore policy should match {kind}"
            );
        }
        // A different app is still recorded.
        assert!(!app_cleanup_policy_matches(
            &policies[0],
            "Notepad",
            Some("C:\\Windows\\notepad.exe"),
            "image",
        ));
    }

    #[test]
    fn mac_app_bundle_paths_with_trailing_slashes_are_literal() {
        for path in ["/Applications/Safe[Box].app", "/Applications/Safe[Box].app/"] {
            let policy = AppCleanupPolicy {
                id: String::new(),
                enabled: true,
                app_name: String::new(),
                app_path: path.into(),
                action: "ignore".into(),
                content_types: vec!["text".into()],
                cleanup_rules: String::new(),
            };
            for kind in ["text", "image", "video", "file"] {
                assert!(app_cleanup_policy_matches(&policy, "SafeBox", Some("/Applications/Safe[Box].app/"), kind));
                assert!(!app_cleanup_policy_matches(&policy, "SafeBox", Some("/Applications/SafeB.app"), kind));
            }
        }
    }

    #[test]
    fn app_policies_match_symlink_and_running_bundle_paths() {
        let root = std::env::temp_dir().join(format!("dewclip-ignored-app-{}", uuid::Uuid::new_v4()));
        let bundle = root.join("System/Browser.app");
        let alias = root.join("Applications/Alternate Name.app");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::create_dir(alias.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&bundle, &alias).unwrap();
        let mut policy = AppCleanupPolicy {
            id: String::new(),
            enabled: true,
            app_name: String::new(),
            app_path: format!("{}/", alias.display()),
            action: "ignore".into(),
            content_types: Vec::new(),
            cleanup_rules: String::new(),
        };
        assert!(app_cleanup_policy_matches(&policy, "Browser", bundle.to_str(), "image"));
        policy.app_path = bundle.to_string_lossy().into_owned();
        assert!(app_cleanup_policy_matches(&policy, "Alternate Name", alias.to_str(), "text"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn app_policy_executable_name_fallback_trims_trailing_slashes() {
        let policy = AppCleanupPolicy {
            id: String::new(),
            enabled: true,
            app_name: String::new(),
            app_path: "/Volumes/Old Disk/Browser.app/".into(),
            action: "ignore".into(),
            content_types: Vec::new(),
            cleanup_rules: String::new(),
        };
        assert!(app_cleanup_policy_matches(&policy, "Browser", Some("/Applications/Browser.app"), "text"));
        assert!(app_cleanup_policy_matches(&policy, "Browser.app", None, "text"));
    }

    #[test]
    fn app_cleanup_policy_match_accepts_executable_name_variant() {
        let policy = AppCleanupPolicy {
            id: "1".to_string(),
            enabled: true,
            app_name: "Codex".to_string(),
            app_path: String::new(),
            action: "clean".to_string(),
            content_types: vec!["text".to_string()],
            cleanup_rules: String::new(),
        };

        assert!(app_cleanup_policy_matches(
            &policy,
            "Codex.exe",
            Some(
                "C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.305.950.0_x64__2p2nqsd0c76g0\\app\\Codex.exe",
            ),
            "text",
        ));
    }

    #[test]
    fn app_cleanup_policy_match_accepts_windows_app_id_variant() {
        let policy = AppCleanupPolicy {
            id: "1".to_string(),
            enabled: true,
            app_name: "Codex".to_string(),
            app_path: "OpenAI.Codex_2p2nqsd0c76g0!App".to_string(),
            action: "clean".to_string(),
            content_types: vec!["text".to_string()],
            cleanup_rules: String::new(),
        };

        assert!(app_cleanup_policy_matches(
            &policy,
            "Codex.exe",
            Some(
                "C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.305.950.0_x64__2p2nqsd0c76g0\\app\\Codex.exe",
            ),
            "text",
        ));
    }
}

pub fn detect_content_type(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("www.")
        || trimmed.contains("://")
            && trimmed.split("://").next().map_or(false, |s| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
            })
    {
        return "url".to_string();
    }

    let mut score = 0;
    let keywords = [
        "import ",
        "const ",
        "let ",
        "var ",
        "function ",
        "class ",
        "pub fn ",
        "impl ",
        "#include",
        "package ",
        "interface ",
        "namespace ",
        "void ",
        "return ",
        "if (",
        "for (",
        "while (",
        "=>",
    ];

    for k in keywords {
        if text.contains(k) {
            score += 1;
        }
    }

    if text.contains(";") {
        score += 1;
    }
    if text.contains("{") && text.contains("}") {
        score += 1;
    }
    if text.contains("</") && text.contains(">") {
        score += 2;
    }

    if score >= 2 {
        return "code".to_string();
    }

    if trimmed.starts_with("{")
        && trimmed.ends_with("}")
        && text.contains(":")
        && text.contains("\"")
    {
        return "code".to_string();
    }

    "text".to_string()
}


#[derive(Debug, Clone, PartialEq)]
pub enum CleanupAction {
    Replace(String),
    /// 「不记录」: content the pattern matches is not recorded.
    Ignore,
}

/// One rule per `pattern => replacement` line. A `# action: ignore` comment
/// line (written by the settings page) applies to the rule line after it.
pub fn parse_cleanup_rules(raw_rules: &str) -> Vec<(Regex, CleanupAction)> {
    let mut rules = Vec::new();
    let mut ignore_next = false;
    for line in raw_rules.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            if let Some((key, value)) = comment.split_once(':') {
                if key.trim().eq_ignore_ascii_case("action") {
                    ignore_next = value.trim().eq_ignore_ascii_case("ignore");
                }
            }
            continue;
        }

        let ignore = std::mem::take(&mut ignore_next);
        let Some((pattern, replacement)) = line.split_once("=>") else {
            continue;
        };
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        let action = if ignore {
            CleanupAction::Ignore
        } else {
            CleanupAction::Replace(
                replacement
                    .trim()
                    .replace(r"\n", "\n")
                    .replace(r"\r", "\r")
                    .replace(r"\t", "\t"),
            )
        };
        if let Ok(regex) = Regex::new(pattern) {
            rules.push((regex, action));
        }
    }
    rules
}

/// Runs the rules top to bottom; None when an ignore rule matches.
pub fn apply_cleanup_rules(text: &str, rules: &[(Regex, CleanupAction)]) -> Option<String> {
    let mut text = text.to_string();
    for (regex, action) in rules {
        match action {
            CleanupAction::Ignore if regex.is_match(&text) => return None,
            CleanupAction::Ignore => {}
            CleanupAction::Replace(replacement) => {
                text = regex.replace_all(&text, replacement.as_str()).into_owned();
            }
        }
    }
    Some(text)
}

#[derive(Clone, Default)]
pub struct CaptureCleanup {
    pub global: std::sync::Arc<[(Regex, CleanupAction)]>,
    pub apps: std::sync::Arc<[(AppCleanupPolicy, Vec<(Regex, CleanupAction)>)]>,
}

impl CaptureCleanup {
    pub fn set_global(&mut self, rules: &str) {
        self.global = parse_cleanup_rules(rules).into();
    }

    pub fn set_apps(&mut self, policies: &str) {
        self.apps = parse_app_cleanup_policies(policies).into_iter().map(|policy| {
            let rules = parse_cleanup_rules(&policy.cleanup_rules);
            (policy, rules)
        }).collect();
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCleanupPolicy {
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_policy_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_path: String,
    #[serde(default = "default_policy_action")]
    pub action: String,
    #[serde(default = "default_policy_content_types")]
    pub content_types: Vec<String>,
    #[serde(default)]
    pub cleanup_rules: String,
}

fn default_policy_enabled() -> bool {
    true
}

fn default_policy_action() -> String {
    "clean".to_string()
}

fn default_policy_content_types() -> Vec<String> {
    vec![
        "text".to_string(),
        "code".to_string(),
        "url".to_string(),
        "rich_text".to_string(),
        "image".to_string(),
        "file".to_string(),
        "video".to_string(),
    ]
}

fn normalize_executable_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    let segment = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    if segment.is_empty() {
        return None;
    }

    let lower = segment.to_ascii_lowercase();
    let normalized = lower.strip_suffix(".exe").unwrap_or(&lower).trim();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized.to_string())
    }
}

fn executable_name_matches(left: &str, right: &str) -> bool {
    match (
        normalize_executable_name(left),
        normalize_executable_name(right),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn app_id_matches_process_path(app_id: &str, process_path: &str) -> bool {
    let trimmed_app_id = app_id.trim();
    let trimmed_process_path = process_path.trim();
    if trimmed_app_id.is_empty() || trimmed_process_path.is_empty() || !trimmed_app_id.contains('!')
    {
        return false;
    }

    let package_family = trimmed_app_id.split('!').next().unwrap_or("").trim();
    let Some((package_name, publisher_id)) = package_family.rsplit_once('_') else {
        return false;
    };

    let normalized_path = trimmed_process_path.replace('/', "\\").to_ascii_lowercase();
    let package_name = package_name.trim().to_ascii_lowercase();
    let publisher_id = publisher_id.trim().to_ascii_lowercase();

    !package_name.is_empty()
        && !publisher_id.is_empty()
        && normalized_path.contains(&package_name)
        && normalized_path.contains(&publisher_id)
}

pub fn parse_app_cleanup_policies(raw_policies: &str) -> Vec<AppCleanupPolicy> {
    serde_json::from_str::<Vec<AppCleanupPolicy>>(raw_policies)
        .unwrap_or_default()
        .into_iter()
        .filter(|policy| {
            policy.enabled
                && (!policy.app_path.trim().is_empty() || !policy.app_name.trim().is_empty())
        })
        .collect()
}

pub fn app_cleanup_policy_matches(
    policy: &AppCleanupPolicy,
    source_app: &str,
    source_app_path: Option<&str>,
    content_type: &str,
) -> bool {
    let allowed = if policy.action.eq_ignore_ascii_case("ignore") {
        // "Don't record this app" covers every kind of content. contentTypes is
        // not editable in the UI and saved policies default to text kinds only,
        // so honouring it here let images and files through.
        true
    } else {
        !policy.content_types.is_empty()
            && policy
                .content_types
                .iter()
                .any(|kind| kind.eq_ignore_ascii_case(content_type))
    };
    if !allowed {
        return false;
    }

    let source_app = source_app.trim();
    let source_app_path = source_app_path.unwrap_or("").trim().trim_end_matches('/');
    let policy_path = policy.app_path.trim();
    let literal_policy_path = policy_path.trim_end_matches('/');
    if !policy_path.is_empty() && !source_app_path.is_empty() {
        if policy_path.len() >= 2 && policy_path.starts_with('/') && policy_path.ends_with('/')
            && !literal_policy_path.to_ascii_lowercase().ends_with(".app")
        {
            let re_str = &policy_path[1..policy_path.len() - 1];
            if let Ok(re) = Regex::new(re_str) {
                if re.is_match(source_app_path) {
                    return true;
                }
            }
        }
        let normalize = crate::infrastructure::app_path::normalize_app_path;
        if literal_policy_path.eq_ignore_ascii_case(source_app_path)
            || normalize(literal_policy_path).eq_ignore_ascii_case(&normalize(source_app_path))
        {
            return true;
        }
        if executable_name_matches(literal_policy_path, source_app_path)
            || app_id_matches_process_path(literal_policy_path, source_app_path)
        {
            return true;
        }
    }

    let policy_name = policy.app_name.trim();
    if !policy_name.is_empty() {
        if policy_name.len() >= 2 && policy_name.starts_with('/') && policy_name.ends_with('/') {
            let re_str = &policy_name[1..policy_name.len() - 1];
            if let Ok(re) = Regex::new(re_str) {
                if re.is_match(source_app) {
                    return true;
                }
            }
        }
        if policy_name.eq_ignore_ascii_case(source_app) {
            return true;
        }
        if executable_name_matches(policy_name, source_app)
            || executable_name_matches(policy_name, source_app_path)
        {
            return true;
        }
    }

    if !literal_policy_path.is_empty()
        && !source_app.is_empty()
        && executable_name_matches(literal_policy_path, source_app)
    {
        return true;
    }
    false
}

fn html_image_sources() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(
        r#"(?i)(<img\b[^>]*?\s+src\s*=\s*["'])([^"']+)(["'][^>]*>)(?:<!--DEWCLIP_REMOTE_SRC:([A-Za-z0-9+/=]+)-->)?"#,
    ).expect("image source pattern"))
}

fn local_image_bytes(src: &str) -> Option<(Vec<u8>, std::path::PathBuf)> {
    let path = resolve_local_image_src_path(src)?;
    let file = std::fs::File::open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((super::MAX_CAPTURE_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= super::MAX_CAPTURE_IMAGE_BYTES).then_some((bytes, path))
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
            format!("{}file://{}{}", &caps[1], target.display(), &caps[3])
        })
        .into_owned()
}

pub(crate) fn has_remote_images(html: &str) -> bool {
    html_image_sources()
        .captures_iter(html)
        .any(|caps| normalize_remote_img_url(&caps[2]).is_some())
}

pub(crate) fn localize_remote_images(
    html: &str,
    data_dir: Option<&Path>,
    pending: &mut PendingAttachments,
    max_bytes: usize,
    enabled: &AtomicBool,
) -> String {
    const MAX_IMAGES: usize = 8;
    let attachments = data_dir.map(|dir| dir.join("attachments"));
    let mut images = std::collections::HashMap::new();
    let mut remaining_bytes = super::MAX_PIPELINE_HTML_BYTES.saturating_sub(html.len());
    html_image_sources()
        .replace_all(html, |caps: &regex::Captures| {
            let Some(url) = normalize_remote_img_url(&caps[2]) else {
                return caps[0].to_string();
            };
            if images.len() < MAX_IMAGES && !images.contains_key(&url) {
                let source = fetch_remote_image(url.clone(), max_bytes, enabled).and_then(|(bytes, ext)| {
                    if let Some(attachments) = &attachments {
                        let _writer = crate::database::ATTACHMENT_WRITERS.read().unwrap();
                        let target =
                            pending.write(attachments, &bytes, ext, stable_bytes_hash(&bytes))?;
                        return Some(format!("file://{}", target.display()));
                    }
                    let estimated_size = bytes.len().div_ceil(3) * 4 + 64;
                    if estimated_size > super::MAX_PIPELINE_HTML_BYTES {
                        return None;
                    }
                    let encoded = general_purpose::STANDARD.encode(bytes);
                    Some(format!("data:{};base64,{encoded}", image_mime_by_ext(ext)))
                });
                images.insert(url.clone(), source);
            }
            if let Some(Some(source)) = images.get(&url) {
                let original = general_purpose::STANDARD.encode(&caps[2]);
                let marker = format!("<!--DEWCLIP_REMOTE_SRC:{original}-->");
                let growth = (source.len() + marker.len()).saturating_sub(caps[2].len());
                if growth <= remaining_bytes {
                    remaining_bytes -= growth;
                    return format!("{}{source}{}{marker}", &caps[1], &caps[3]);
                }
            }
            caps[0].to_string()
        })
        .into_owned()
}

pub(crate) fn html_with_original_image_sources(html: &str) -> std::borrow::Cow<'_, str> {
    if !html.contains("<!--DEWCLIP_REMOTE_SRC:") {
        return std::borrow::Cow::Borrowed(html);
    }
    html_image_sources().replace_all(html, |caps: &regex::Captures| {
        let original = caps
            .get(4)
            .and_then(|s| general_purpose::STANDARD.decode(s.as_str()).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok());
        match original {
            Some(src) => format!("{}{src}{}", &caps[1], &caps[3]),
            None => caps[0].to_string(),
        }
    })
}

pub fn parse_cf_html(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }

    enum HtmlEncoding {
        Utf8,
        Utf16Le,
    }

    let detect_encoding = |data: &[u8]| -> HtmlEncoding {
        if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xFE {
            return HtmlEncoding::Utf16Le;
        }
        // Heuristic for UTF-16LE
        if data.len() >= 4 && data[1] == 0 && data[3] == 0 {
            return HtmlEncoding::Utf16Le;
        }
        HtmlEncoding::Utf8
    };

    let encoding = detect_encoding(raw);
    let raw_str = match encoding {
        HtmlEncoding::Utf8 => String::from_utf8_lossy(raw).to_string(),
        HtmlEncoding::Utf16Le => {
            let u16_buf: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u16_buf)
        }
    };

    let parse_offset = |key: &str| -> Option<usize> {
        let idx = raw_str.find(key)?;
        let val_start = idx + key.len();
        let val_str: String = raw_str[val_start..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || c.is_whitespace())
            .collect();
        val_str.trim().parse::<usize>().ok()
    };

    let start_html = parse_offset("StartHTML:");
    let end_html = parse_offset("EndHTML:");
    let start_frag = parse_offset("StartFragment:");
    let end_frag = parse_offset("EndFragment:");

    // Prefer the full HTML range to preserve document-wide styles (CSS)
    let (s, e, is_full_doc) = if let (Some(s_h), Some(e_h)) = (start_html, end_html) {
        (s_h, e_h, true)
    } else if let (Some(s_f), Some(e_f)) = (start_frag, end_frag) {
        (s_f, e_f, false)
    } else {
        (0, 0, false)
    };

    if s < e {
        let content = match encoding {
            // The offsets count bytes of the original data. Ones that are out
            // of range or split a character are wrong; use the markers below.
            HtmlEncoding::Utf8 => raw
                .get(s..e)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(str::to_string),
            HtmlEncoding::Utf16Le => {
                if e <= raw.len() {
                    let u16_buf: Vec<u16> = raw[s..e]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    Some(String::from_utf16_lossy(&u16_buf))
                } else {
                    None
                }
            }
        };

        if let Some(c) = content {
            if is_full_doc {
                return Some(c);
            } else {
                return Some(repair_html_fragment(&c));
            }
        }
    }

    // Fallback search for fragments if offsets failed or produced invalid results
    let start_marker = "<!--StartFragment-->";
    let end_marker = "<!--EndFragment-->";
    if let Some(s_idx) = raw_str.find(start_marker) {
        let after_s = s_idx + start_marker.len();
        if let Some(e_idx) = raw_str[after_s..].find(end_marker) {
            return Some(repair_html_fragment(&raw_str[after_s..after_s + e_idx]));
        }
    }

    // Last resort heuristics
    if raw_str.contains("Version:") {
        let mut in_header = true;
        let mut cleaned_lines = Vec::new();
        for line in raw_str.lines() {
            let trimmed = line.trim();
            if in_header {
                let lower = trimmed.to_ascii_lowercase();
                let is_header_key = lower.starts_with("version:")
                    || lower.starts_with("starthtml:")
                    || lower.starts_with("endhtml:")
                    || lower.starts_with("startfragment:")
                    || lower.starts_with("endfragment:")
                    || lower.starts_with("sourceurl:");

                if is_header_key || trimmed.is_empty() {
                    continue;
                }
                in_header = false;
            }
            cleaned_lines.push(line);
        }

        let cleaned = cleaned_lines.join("\n").trim().to_string();
        if looks_like_html_fragment_shallow(&cleaned) {
            return Some(repair_html_fragment(&cleaned));
        }

        if let Some(first_bracket) = raw_str.find('<') {
            let potential = &raw_str[first_bracket..];
            if looks_like_html_fragment_shallow(potential) {
                return Some(repair_html_fragment(potential));
            }
        }
    }

    if looks_like_html_fragment_shallow(&raw_str) {
        return Some(repair_html_fragment(&raw_str));
    }

    None
}

#[cfg(test)]
mod type_and_sensitive_tests {
    use super::*;

    mod detect_content_type_tests {
        use super::*;

        #[test]
        fn http_url() {
            assert_eq!(detect_content_type("http://example.com"), "url");
        }

        #[test]
        fn https_url() {
            assert_eq!(detect_content_type("https://example.com/path?q=1"), "url");
        }

        #[test]
        fn ftp_url() {
            assert_eq!(
                detect_content_type("ftp://files.example.com/doc.pdf"),
                "url"
            );
        }

        #[test]
        fn custom_protocol_url() {
            assert_eq!(detect_content_type("myapp+custom://open/page"), "url");
        }

        #[test]
        fn www_url() {
            assert_eq!(detect_content_type("www.example.com"), "url");
        }

        #[test]
        fn url_with_whitespace() {
            assert_eq!(detect_content_type("  https://example.com  "), "url");
        }

        #[test]
        fn plain_text_not_url() {
            assert_eq!(detect_content_type("hello world"), "text");
        }

        #[test]
        fn colon_slash_slash_in_plain_text_no_valid_scheme() {
            // "://foo" alone — the part before :// is empty
            assert_eq!(detect_content_type("://foo"), "text");
        }

        #[test]
        fn code_snippet() {
            assert_eq!(
                detect_content_type("const x = 1; function foo() {}"),
                "code"
            );
        }
    }

}
