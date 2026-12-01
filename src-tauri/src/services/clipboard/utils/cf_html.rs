use super::plain_text::{normalize_clipboard_plain_text, preserve_html_text_whitespace};
use super::rich_text::looks_like_html_fragment_shallow;
use regex::Regex;
use std::sync::OnceLock;

pub(super) fn extract_renderable_html_region(html: &str) -> String {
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

pub fn looks_like_cf_html_header_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("version:0.9")
        || (lower.contains("starthtml:") && lower.contains("startfragment:"))
}

pub(super) fn strip_cf_html_fragment_markers(html: &str) -> String {
    html.replace("<!--StartFragment-->", "")
        .replace("<!--EndFragment-->", "")
        .replace("<!-- start fragment -->", "")
        .replace("<!-- end fragment -->", "")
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
