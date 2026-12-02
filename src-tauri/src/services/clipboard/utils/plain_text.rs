use super::cf_html::{
    extract_renderable_html_region, looks_like_cf_html_header_text, parse_cf_html,
    repair_html_fragment, strip_cf_html_fragment_markers,
};
use super::html_images::{attach_rich_image_fallback, split_rich_html_and_image_fallback};
use super::rich_text::{
    attach_rich_named_formats, derive_rich_text_content, looks_like_html_fragment,
    split_rich_html_and_named_formats,
};
use crate::database::is_text_type;
use crate::domain::models::ClipboardEntry;
use regex::Regex;
use std::sync::OnceLock;

const HTML_PREVIEW_MAX_CHARS: usize = 5000;
const HTML_PREVIEW_MAX_ROWS: usize = 10;
pub(super) const HTML_TRUNCATION_SUFFIX: &str = "... [HTML Truncated]";
const TEXT_PREVIEW_MAX_CHARS: usize = 500;
const TEXT_PREVIEW_TRUNCATED_CHARS: usize = TEXT_PREVIEW_MAX_CHARS - 3;
const RICH_TEXT_PREVIEW_FALLBACK: &str = "[Rich Text Content]";

/// Normalize line endings only; keep leading/trailing spaces and tabs (#97).
pub fn normalize_clipboard_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub(super) fn is_whitespace_only(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_whitespace())
}

fn has_edge_whitespace(text: &str) -> bool {
    let normalized = normalize_clipboard_line_endings(text);
    !normalized.is_empty() && normalized != normalized.trim()
}

pub(super) fn preserve_html_text_whitespace(text: &str) -> String {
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

pub(super) fn collapse_preview_whitespace(text: &str) -> String {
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

pub(super) fn is_office_style_definition_text(text: &str) -> bool {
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

pub(super) fn strip_office_preview_noise(text: &str) -> String {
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

pub(super) fn sanitize_rich_text_plain_text(text: &str) -> String {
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

pub(super) fn extract_plain_text_from_htmlish(text: &str) -> String {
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
