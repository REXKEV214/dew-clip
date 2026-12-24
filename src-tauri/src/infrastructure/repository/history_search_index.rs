use crate::database::{has_sensitive_tag, is_text_type};
use crate::infrastructure::encryption::is_encrypted_value;
use rusqlite::{params, Connection};
use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// 索引仅属于本次数据库连接，关闭后不会在历史库或备份中留下明文词片段。
pub(super) fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.history_trigrams USING fts5(
            body, tokenize='trigram case_sensitive 1', content='', contentless_delete=1, detail=none);
         CREATE TEMP TABLE IF NOT EXISTS search_pending(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS search_unindexed(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS search_snapshot(version INTEGER NOT NULL, ready INTEGER NOT NULL);"
    )?;
    for (name, event, id) in [
        ("history_insert", "INSERT ON main.clipboard_history", "new.id"),
        ("history_update", "UPDATE OF content_type,content,preview,html_content,source_app,note,tags,ocr_text ON main.clipboard_history", "new.id"),
        ("history_delete", "DELETE ON main.clipboard_history", "old.id"),
        ("tag_insert", "INSERT ON main.entry_tags", "new.entry_id"),
        ("tag_delete", "DELETE ON main.entry_tags", "old.entry_id"),
        ("tag_update_old", "UPDATE ON main.entry_tags", "old.entry_id"),
        ("tag_update_new", "UPDATE ON main.entry_tags", "new.entry_id"),
    ] {
        conn.execute_batch(&format!("CREATE TEMP TRIGGER IF NOT EXISTS search_{name} AFTER {event} BEGIN
            DELETE FROM history_trigrams WHERE rowid={id};
            INSERT INTO search_pending SELECT {id} WHERE NOT EXISTS (SELECT 1 FROM search_pending WHERE id={id});
            END;"))?;
    }
    Ok(())
}

// 三字符索引也能查两个汉字。正文和查询都把相邻的非 ASCII 字符隔开，
// 如“常用”变为“常 用”。索引只筛选候选，最终仍在原文逐词核对。
fn index_text(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut previous_non_ascii = false;
    for ch in text.chars() {
        if previous_non_ascii && !ch.is_ascii() {
            result.push(' ');
        }
        result.push(ch);
        previous_non_ascii = !ch.is_ascii();
    }
    Cow::Owned(result)
}

fn snapshot_current(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema, search_snapshot, pragma_data_version
        WHERE version=data_version)",
        [],
        |r| r.get(0),
    )
}

pub(crate) fn fill_batch(conn: &Connection) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    if !snapshot_current(&tx)? {
        // 其他连接提交的更改不会触发本连接的临时触发器。
        tx.execute_batch(
            "INSERT INTO history_trigrams(history_trigrams) VALUES('delete-all');
            DELETE FROM search_unindexed;
            DELETE FROM search_pending;
            INSERT INTO search_pending SELECT id FROM clipboard_history;
            DELETE FROM search_snapshot;
            INSERT INTO search_snapshot SELECT data_version, 0 FROM pragma_data_version;",
        )?;
    }
    let mut pending = tx.prepare_cached("SELECT id FROM search_pending ORDER BY id LIMIT 64")?;
    let ids = pending
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(pending);
    {
        let mut select = tx.prepare_cached("SELECT content_type,content,preview,html_content,source_app,note,ocr_text,tags,
            (SELECT json_group_array(tag) FROM entry_tags WHERE entry_id=ch.id) FROM clipboard_history ch WHERE id=?")?;
        let mut insert =
            tx.prepare_cached("INSERT INTO history_trigrams(rowid,body) VALUES (?1,?2)")?;
        let mut forget = tx.prepare_cached("DELETE FROM search_unindexed WHERE id=?")?;
        let mut complete = tx.prepare_cached("DELETE FROM search_pending WHERE id=?")?;
        for id in &ids {
            forget.execute([id])?;
            let mut rows = select.query([id])?;
            if let Some(row) = rows.next()? {
                let ty = row.get_ref(0)?.as_str()?;
                let content = row.get_ref(1)?.as_str()?;
                let preview = row.get_ref(2)?.as_str()?;
                let html = row.get_ref(3)?.as_str_or_null()?.unwrap_or("");
                let tags = serde_json::from_str::<Vec<String>>(row.get_ref(7)?.as_str()?);
                let normalized: Vec<String> = row.get(8).and_then(|s: String| {
                    serde_json::from_str(&s).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            8,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })
                })?;
                if [content, preview, html]
                    .iter()
                    .any(|v| is_encrypted_value(v))
                    || tags.as_ref().map_or(true, |tags| has_sensitive_tag(tags))
                    || has_sensitive_tag(&normalized)
                {
                    tx.execute("INSERT INTO search_unindexed VALUES(?)", [id])?;
                } else {
                    let mut fields = vec![row.get_ref(4)?.as_str()?, row.get_ref(5)?.as_str()?];
                    fields.extend(normalized.iter().map(String::as_str));
                    if is_text_type(ty) {
                        fields.push(content);
                        if !preview.is_ascii() || !content.starts_with(preview) {
                            fields.push(preview);
                        }
                    }
                    if matches!(ty, "file" | "video") {
                        fields.extend(crate::services::clipboard::file_names(content));
                    }
                    if ty == "image" {
                        fields.extend(row.get_ref(6)?.as_str_or_null()?);
                    }
                    if fields.iter().any(|field| field.contains('\0')) {
                        tx.execute("INSERT INTO search_unindexed VALUES(?)", [id])?;
                    } else {
                        let mut body = String::with_capacity(fields.iter().map(|s| s.len() + 1).sum());
                        for field in fields {
                            if !field.is_empty() {
                                let start = body.len();
                                if field.is_ascii() {
                                    body.push_str(field);
                                    body[start..].make_ascii_lowercase();
                                } else {
                                    body.push_str(&field.to_lowercase());
                                }
                                body.push('\n');
                            }
                        }
                        insert.execute(params![id, index_text(&body).as_ref()])?;
                    }
                }
            }
            complete.execute([id])?;
        }
    }
    if ids.len() < 64 {
        tx.execute("UPDATE search_snapshot SET ready=1 WHERE ready=0", [])?;
    }
    tx.commit()?;
    Ok(ids.len())
}

pub(crate) fn start(conn: &Arc<Mutex<Connection>>) {
    let database = Arc::downgrade(conn);
    std::thread::spawn(move || while let Some(conn) = database.upgrade() {
        let delay = match fill_batch(&conn.lock().unwrap()) {
            Ok(0) => Duration::from_secs(2),
            Ok(_) => Duration::from_millis(5),
            Err(error) => {
                crate::error!(">>> [SEARCH] {error}");
                Duration::from_secs(10)
            }
        };
        drop(conn);
        std::thread::sleep(delay);
    });
}

pub(super) fn candidates(conn: &Connection, words: &[&str]) -> rusqlite::Result<Option<Vec<i64>>> {
    let mut grams = Vec::new();
    for word in words.iter().filter(|word| !word.contains('\0')).take(16) {
        let chars: Vec<_> = index_text(word).chars().collect();
        for triple in chars
            .windows(3)
            .step_by((chars.len() / 8).max(1))
            .chain(chars.windows(3).next_back())
        {
            let gram = triple.iter().collect::<String>();
            let quoted = format!("\"{}\"", gram.replace('"', "\"\""));
            if !grams.contains(&quoted) {
                grams.push(quoted);
            }
        }
    }
    if grams.is_empty()
        || !snapshot_current(conn)?
        || !conn.query_row("SELECT ready FROM search_snapshot", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(None);
    }
    // 常见词直接按显示顺序读取，避免先枚举几万条匹配再排序。
    let mut stmt = conn.prepare_cached(
        "SELECT rowid FROM history_trigrams WHERE history_trigrams MATCH ?1
        UNION ALL SELECT id FROM search_unindexed
        UNION ALL SELECT id FROM search_pending LIMIT 513",
    )?;
    let hits = stmt
        .query_map([grams.join(" AND ")], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((hits.len() <= 512).then_some(hits))
}
