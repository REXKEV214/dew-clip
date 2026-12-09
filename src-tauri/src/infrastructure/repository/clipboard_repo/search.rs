use super::*;
use crate::services::clipboard::entry_matches_search;

fn like_pattern(term: &str) -> String {
    format!(
        "%{}%",
        term.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

fn search_condition(
    term: &str,
    words: &[&str],
    tag_only: bool,
    note_only: bool,
) -> (String, &'static str, &'static str) {
    if tag_only {
        return (
            "EXISTS(SELECT 1 FROM entry_tags WHERE entry_id=ch.id AND dewclip_lower(tag)=?2)"
                .into(),
            "",
            "0",
        );
    }
    if note_only {
        return (
            "TRIM(note)!='' AND instr(dewclip_lower(note),?2)>0".into(),
            "",
            "0",
        );
    }
    let single = words.len() == 1;
    let word = if single { "?2" } else { "w.value" };
    let contains = |field: &str| {
        // Unicode 小写中的 İ 和 K 也会产生 ASCII 字母。
        if single
            && !term.contains('\u{307}')
            && term.chars().all(|c| !c.is_uppercase() && !c.is_lowercase())
        {
            format!("instr(({field}), {word})>0")
        } else if single
            && term.is_ascii()
            && !term.contains(['i', 'k'])
            && !term.contains('\0')
            && term.len() < 16000
        {
            format!("({field}) LIKE ?3 ESCAPE '\\'")
        } else {
            format!("instr(dewclip_lower({field}), {word})>0")
        }
    };
    let ocr = if single {
        "hit.value IS NOT NULL".into()
    } else {
        format!("(hit.value IS NOT NULL AND EXISTS(SELECT 1 FROM json_each(hit.value) WHERE value={word}))")
    };
    let predicate = format!(
        "({ocr} OR {} OR {} OR
        (content_type IN ('text','code','url','rich_text') AND ({} OR {})) OR
        (content_type IN ('file','video') AND dewclip_file_names_match({DECODED_CONTENT},{word})) OR
        EXISTS(SELECT 1 FROM entry_tags WHERE entry_id=ch.id AND {}))",
        contains("source_app"),
        contains("coalesce(note,'')"),
        contains(DECODED_PREVIEW),
        contains(DECODED_CONTENT),
        contains("tag")
    );
    let predicate = if single {
        predicate
    } else {
        format!("NOT EXISTS(SELECT 1 FROM json_each(?4) w WHERE NOT {predicate})")
    };
    (
        predicate,
        "CROSS JOIN json_each(json_array(CASE WHEN content_type='image' AND ocr_text IS NOT NULL
        THEN dewclip_ocr_hits(ocr_text,?4) END)) hit",
        "hit.value IS NOT NULL",
    )
}

fn search_sql(
    term: &str,
    words: &[&str],
    tag_only: bool,
    note_only: bool,
    kind: Option<&str>,
    restriction: &str,
) -> String {
    let (condition, ocr_join, ocr_flag) = search_condition(term, words, tag_only, note_only);
    let columns = history_columns("ch.id");
    let order = ClipboardSortMode::Manual.order_clause();
    let filter = type_filter_sql(kind).replace(":kind", "?1");
    format!(
        "SELECT {columns}, {ocr_flag} FROM clipboard_history ch {ocr_join}
        WHERE {restriction} AND {filter} AND {condition} AND {HISTORY_READABLE}
        ORDER BY {order} LIMIT ?5 OFFSET ?6"
    )
}

impl SqliteClipboardRepository {
    pub fn search_filtered(
        &self,
        query: &str,
        limit: i32,
        tag_only: bool,
        note_only: bool,
        kind: Option<&str>,
    ) -> Result<Vec<ClipboardEntry>, String> {
        self.search_page(query, limit, 0, tag_only, note_only, kind, Vec::new())
    }

    pub(crate) fn search_page(
        &self,
        query: &str,
        limit: i32,
        offset: i32,
        tag_only: bool,
        note_only: bool,
        kind: Option<&str>,
        session: Vec<&ClipboardEntry>,
    ) -> Result<Vec<ClipboardEntry>, String> {
        let term = query.trim().to_lowercase();
        if limit <= 0 || (term.is_empty() && (tag_only || !note_only)) {
            return Ok(Vec::new());
        }
        let guard = self.history_connection()?;
        let conn = guard.unchecked_transaction().map_err(|e| e.to_string())?;
        let mode = ClipboardSortMode::Manual;
        let words: Vec<_> = term.split_whitespace().collect();
        let mut matches = Vec::new();
        let mut seen = HashSet::new();
        let mut exists = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM clipboard_history WHERE id=?)")
            .map_err(|e| e.to_string())?;
        for item in session {
            if !matches_type(item, kind)
                || !entry_matches_search(item, &term, tag_only, note_only)
                || (item.id != 0 && !seen.insert(item.id))
                || (item.id > 0
                    && exists
                        .query_row([item.id], |r| r.get::<_, bool>(0))
                        .map_err(|e| e.to_string())?)
            {
                continue;
            }
            let mut item = item.clone();
            item.ocr_match = !tag_only
                && !note_only
                && item.content_type == "image"
                && item
                    .ocr_text
                    .as_ref()
                    .is_some_and(|t| words.iter().any(|w| t.to_lowercase().contains(w)));
            matches.push(item);
        }
        let offset = offset.max(0) as usize;
        // 即使所有会话命中都在前面，这些数据库记录也必定位于上一页。
        let skip = offset.saturating_sub(matches.len());
        let count = limit as usize + offset - skip;
        let candidate_words = if tag_only || note_only {
            vec![term.as_str()]
        } else {
            words.clone()
        };
        let candidates = crate::infrastructure::repository::history_search_index::candidates(
            &conn,
            &candidate_words,
        )
        .map_err(|e| e.to_string())?;
        let restriction = match &candidates {
            None => "?7 IS NULL",
            Some(ids) if ids.is_empty() => "0 AND ?7 IS NOT NULL",
            Some(_) => "ch.id IN (SELECT value FROM json_each(?7))",
        };
        let ids = candidates.map(|ids| serde_json::to_string(&ids).unwrap());
        let sql = search_sql(&term, &words, tag_only, note_only, kind, restriction);
        let mut stmt = conn.prepare_cached(&sql).map_err(|e| e.to_string())?;
        let words_json = serde_json::to_string(&words).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                params![
                    kind,
                    term,
                    like_pattern(&term),
                    words_json,
                    count,
                    skip,
                    ids
                ],
                Self::list_row,
            )
            .map_err(|e| e.to_string())?;
        for row in rows {
            matches.push(row.map_err(|e| e.to_string())?);
        }
        matches.sort_by(|a, b| mode.compare(a, b));
        Ok(matches
            .into_iter()
            .skip(offset - skip)
            .take(limit as usize)
            .collect())
    }
}

#[cfg(test)]
#[test]
fn filtered_search_uses_display_order_and_evaluates_ocr_once() {
    let conn = Connection::open_in_memory().unwrap();
    super::super::migrations::run_migrations(&conn).unwrap();
    register_history_functions(&conn).unwrap();
    let sql = search_sql(
        "screen notes",
        &["screen", "notes"],
        false,
        false,
        Some("image"),
        "?7 IS NULL",
    );
    let args = params![
        "image",
        "screen notes",
        "%screen notes%",
        r#"["screen","notes"]"#,
        81,
        0,
        None::<String>
    ];
    let plan = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map(args, |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
        .join(" | ");
    eprintln!("filtered search: {plan}");
    assert!(
        plan.contains("idx_history_type_display_order") && !plan.contains("TEMP B-TREE"),
        "{plan}"
    );
    let ops = conn
        .prepare(&format!("EXPLAIN {sql}"))
        .unwrap()
        .query_map(args, |row| row.get::<_, Option<String>>(5))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        ops.into_iter()
            .flatten()
            .filter(|name| name.starts_with("dewclip_ocr_hits("))
            .count(),
        1
    );
}
