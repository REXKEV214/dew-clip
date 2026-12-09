use super::cf_html::{looks_like_cf_html_header_text, parse_cf_html};
use super::plain_text::{
    collapse_preview_whitespace, extract_plain_text_from_htmlish, is_office_style_definition_text,
    is_whitespace_only, normalize_clipboard_line_endings, sanitize_rich_text_plain_text,
    strip_office_preview_noise,
};
use base64::{engine::general_purpose, Engine as _};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub const RICH_NAMED_FORMATS_PREFIX: &str = "<!--DEWCLIP_RICH_FORMATS:";
pub const RICH_NAMED_FORMATS_SUFFIX: &str = "-->";

#[derive(Serialize, Deserialize)]
struct StoredNamedClipboardFormat {
    name: String,
    data_base64: String,
}

pub(super) fn looks_like_html_fragment_shallow(text: &str) -> bool {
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

pub fn app_likely_word_processor(source_app: &str, bundle_id: Option<&str>) -> bool {
    if matches!(bundle_id, Some("com.apple.TextEdit" | "com.microsoft.Word" | "com.apple.iWork.Pages")) {
        return true;
    }
    if app_likely_spreadsheet(source_app, None) {
        return false;
    }

    let haystack = build_app_haystack(source_app, None);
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

pub fn rtf_bytes_from_named_formats(
    formats: &[crate::domain::models::NamedClipboardFormat],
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

pub fn attach_rich_named_formats(
    html: &str,
    formats: &[crate::domain::models::NamedClipboardFormat],
) -> String {
    if let [rtf] = formats {
        if rtf.name == "Rich Text Format" && !rtf.data.is_empty() {
            return format!("{}\n{RICH_NAMED_FORMATS_PREFIX}rtf:{}{RICH_NAMED_FORMATS_SUFFIX}",
                html.trim_end(), general_purpose::STANDARD.encode(&rtf.data));
        }
    }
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
    Vec<crate::domain::models::NamedClipboardFormat>,
) {
    if let Some(start) = html.rfind(RICH_NAMED_FORMATS_PREFIX) {
        let marker_start = start + RICH_NAMED_FORMATS_PREFIX.len();
        if let Some(end_rel) = html[marker_start..].find(RICH_NAMED_FORMATS_SUFFIX) {
            let marker_end = marker_start + end_rel;
            let payload = html[marker_start..marker_end].trim();

            if let Some(encoded) = payload.strip_prefix("rtf:") {
                if let Ok(data) = general_purpose::STANDARD.decode(encoded) {
                    let clean = format!("{}{}", &html[..start], &html[marker_end + RICH_NAMED_FORMATS_SUFFIX.len()..]);
                    return (clean.trim().into(), vec![crate::domain::models::NamedClipboardFormat {
                        name: "Rich Text Format".into(), data,
                    }]);
                }
            }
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
                                crate::domain::models::NamedClipboardFormat {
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
