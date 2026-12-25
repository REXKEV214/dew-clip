use super::{encryption, is_text_type, ClipboardEntry};
use crate::domain::models::MatchExcerpt;
use crate::services::clipboard::derive_rich_text_content;
use rusqlite::{params, Connection, Result};
use std::collections::HashSet;
use unicode_segmentation::GraphemeCursor;

const READ_LIMIT: usize = 32 * 1024 * 1024;
const LIST_CHARS: usize = 2000;
const BEFORE_MATCH: usize = 40;
const EXCERPT_CHARS: usize = 200;

// 保持与搜索条件相同的小写规则。转换后的字节偏移只能用来定位原文中的字符。
fn first_match(text: &str, words: &[&str], needs_lower: bool) -> Option<usize> {
    let earliest = |value: &str| words.iter().filter_map(|word| value.find(word)).min();
    if !needs_lower {
        return earliest(text);
    }
    let lower = text.to_lowercase();
    let hit = earliest(&lower)?;
    if text.is_ascii() || text.get(..hit) == Some(&lower[..hit]) {
        return Some(hit);
    }
    let mut offset = 0;
    for (index, ch) in text.char_indices() {
        offset += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset > hit {
            return Some(index);
        }
    }
    None
}

fn excerpt(text: &str, words: &[&str], needs_lower: bool) -> Option<String> {
    let hit = first_match(text, words, needs_lower)?;
    let mut start = text[..hit]
        .char_indices()
        .rev()
        .nth(BEFORE_MATCH - 1)
        .map_or(0, |(i, _)| i);
    // 只检查两个切点附近的字素。边界落在组合表情中时，向内收至完整字素。
    let mut left = GraphemeCursor::new(start, text.len(), true);
    if !left.is_boundary(text, 0).ok()? {
        start = left.next_boundary(text, 0).ok()??;
    }
    if start > hit {
        return None;
    }
    let limit = EXCERPT_CHARS - usize::from(start > 0);
    let mut chars = text[start..].char_indices();
    let mut end = text.len();
    if let Some((last, _)) = chars.nth(limit - 1) {
        if chars.next().is_some() {
            end = start + last;
            let mut right = GraphemeCursor::new(end, text.len(), true);
            if !right.is_boundary(text, 0).ok()? {
                end = right.prev_boundary(text, 0).ok()??;
            }
        }
    }
    if hit >= end {
        return None;
    }
    let mut result = String::with_capacity(end - start + 6);
    if start > 0 {
        result.push('…');
    }
    result.push_str(&text[start..end]);
    if end < text.len() {
        result.push('…');
    }
    Some(result)
}

fn needs_content(
    item: &ClipboardEntry,
    words: &[&str],
    needs_lower: bool,
    check_html: bool,
) -> bool {
    if (!check_html && item.content.len() <= LIST_CHARS) || !is_text_type(&item.content_type) {
        return false;
    }
    let visible = |text: &str| {
        words.iter().any(|word| text.contains(word))
            || (needs_lower && first_match(text, words, true).is_some())
    };
    if visible(&item.preview) {
        return false;
    }
    // 列表查询为判断是否截断多取了一个字符，卡片实际只能看到前 2000 字。
    match item.content.char_indices().nth(LIST_CHARS) {
        Some((end, _)) => !visible(&item.content[..end]),
        None => check_html && !visible(&item.content),
    }
}

pub(super) fn fill(
    conn: &Connection,
    page: &mut [ClipboardEntry],
    words: &[&str],
    session: &HashSet<i64>,
) -> Result<()> {
    let needs_lower = words.iter().any(|word| {
        word.chars()
            .any(|c| c.is_uppercase() || c.is_lowercase() || c == '\u{307}')
    });
    let mut remaining = READ_LIMIT;
    for item in page {
        let image = item.content_type == "image";
        let in_session = item.id == 0 || session.contains(&item.id);
        let check_html = in_session
            && item.content_type == "rich_text"
            && item.preview.trim().is_empty()
            && item.html_content.is_some();
        if !item.ocr_match && !needs_content(item, words, needs_lower, check_html) {
            continue;
        }
        let found = if in_session {
            let text = if image {
                let Some(text) = item.ocr_text.as_deref() else {
                    continue;
                };
                text
            } else {
                &item.content
            };
            if text.len() > remaining {
                break;
            }
            remaining -= text.len();
            let hit = excerpt(text, words, needs_lower);
            if check_html && hit.is_none() {
                // 临时富文本可能只有 HTML。与 entry_matches_search 使用同一份可见文字。
                let html = item.html_content.as_deref();
                let bytes = html.map_or(0, str::len);
                if bytes > remaining {
                    break;
                }
                remaining -= bytes;
                excerpt(&derive_rich_text_content(text, html), words, needs_lower)
            } else {
                hit
            }
        } else {
            // SQLite 先从行头取存储字节数，超额时 CASE 不读取正文。密文按解密前的长度计。
            let sql = if image {
                "SELECT CASE WHEN octet_length(ocr_text)<=?3 THEN ocr_text END
                 FROM clipboard_history WHERE id=?1 AND created_at=?2"
            } else {
                "SELECT CASE WHEN octet_length(content)<=?3 THEN content END
                 FROM clipboard_history WHERE id=?1 AND created_at=?2"
            };
            let mut stmt = conn.prepare_cached(sql)?;
            let mut rows = stmt.query(params![item.id, item.created_at, remaining])?;
            let Some(row) = rows.next()? else { continue };
            let Some(bytes) = row.get_ref(0)?.as_bytes_or_null()? else {
                break;
            };
            remaining -= bytes.len();
            let Ok(raw) = std::str::from_utf8(bytes) else {
                continue;
            };
            if !image && encryption::is_encrypted_value(raw) {
                let Ok(plain) = encryption::decrypt_stored_value(raw) else {
                    continue;
                };
                excerpt(&plain, words, needs_lower)
            } else {
                excerpt(raw, words, needs_lower)
            }
        };
        item.match_excerpt = found.map(|text| MatchExcerpt {
            source: if image { "ocr" } else { "content" },
            text,
        });
    }
    Ok(())
}
