use super::{
    now_ms, ClipboardEntry, ConfirmedEntry, EntryIdentity, SqliteClipboardRepository, SELECTION_CHANGED,
};
use crate::error::{AppError, AppResult};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

const UNDO_MS: i64 = 60_000;
const EXPIRY_BATCH_SIZE: usize = 500;
pub(crate) const UNDO_EXPIRED: &str = "undo_expired";

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingHistoryDeletion {
    pub undo_id: i64,
    pub count: usize,
    pub expires_at: i64,
}

#[derive(Debug)]
pub(crate) struct DeletedHistory {
    pub pending: PendingHistoryDeletion,
    pub identities: HashSet<EntryIdentity>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RestoredHistory {
    pub count: usize,
    pub next: Option<PendingHistoryDeletion>,
    #[serde(skip)]
    pub identities: Vec<EntryIdentity>,
}

fn history_columns(conn: &Connection) -> rusqlite::Result<(String, String)> {
    conn.query_row(
        "SELECT group_concat(printf('\"%w\"', name), ','), group_concat(printf('h.\"%w\"', name), ',')
         FROM pragma_table_info('clipboard_history') WHERE name <> 'id'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

fn pending(conn: &Connection, id: Option<i64>, now: i64) -> rusqlite::Result<Option<PendingHistoryDeletion>> {
    conn.query_row(
        "SELECT batch_id, count(*), min(expires_at) FROM (
             SELECT batch_id, expires_at FROM deleted_history
             UNION ALL SELECT batch_id, expires_at FROM temp.deleted_session_history
         ) WHERE ?1 IS NULL OR batch_id = ?1 GROUP BY batch_id
         HAVING min(expires_at) > ?2 AND max(expires_at) <= ?3
         ORDER BY batch_id DESC LIMIT 1",
        params![id, now, now + UNDO_MS],
        |row| {
            Ok(PendingHistoryDeletion {
                undo_id: row.get(0)?,
                count: row.get(1)?,
                expires_at: row.get(2)?,
            })
        },
    )
    .optional()
}

pub(crate) fn pending_deletion(conn: &Connection) -> AppResult<Option<PendingHistoryDeletion>> {
    Ok(pending(conn, None, now_ms())?)
}

pub(super) fn session_attachment_references(
    conn: &Connection,
    patterns: &super::AttachmentNames,
    references: &mut HashSet<usize>,
) -> rusqlite::Result<()> {
    // 临时表只属于保存会话的连接。临时引用不应取消附件原有的清理申请。
    let has_session: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_temp_schema WHERE name='deleted_session_history')",
        [],
        |row| row.get(0),
    )?;
    if has_session {
        let mut stmt = conn.prepare(
            "SELECT json_extract(entry,'$.content'), json_extract(entry,'$.html_content')
             FROM temp.deleted_session_history",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            patterns.references(row.get_ref(0)?.as_str()?, references);
            if let Some(html) = row.get_ref(1)?.as_str_or_null()? {
                patterns.references(html, references);
            }
        }
    }
    Ok(())
}

fn selection_changed() -> AppError {
    AppError::Validation(SELECTION_CHANGED.into())
}

// 清空只选未置顶且没有标签的记录。明确选中时，整组身份和置顶状态都必须仍然匹配。
pub(crate) fn delete_history(
    conn: &Connection,
    session: &mut VecDeque<ClipboardEntry>,
    selection: Option<&[ConfirmedEntry]>,
) -> AppResult<Option<DeletedHistory>> {
    let mut selected = HashMap::new();
    if let Some(entries) = selection {
        for entry in entries.iter().filter(|entry| entry.id != 0) {
            if selected
                .insert(entry.id, entry)
                .is_some_and(|prior| prior != entry)
            {
                return Err(selection_changed());
            }
        }
        if selected.is_empty() {
            return Ok(None);
        }
    }
    let temporary: Vec<_> = session
        .iter()
        .filter(|entry| {
            entry.id < 0
                && match selection {
                    None => !entry.is_pinned && entry.tags.is_empty(),
                    Some(_) => selected.get(&entry.id).is_some_and(|item| {
                        item.identity().matches(entry) && item.is_pinned == entry.is_pinned
                    }),
                }
        })
        .collect();
    let stored: Vec<_> = selected.values().filter(|entry| entry.id > 0).collect();
    if selection.is_some() && temporary.len() + stored.len() != selected.len() {
        return Err(selection_changed());
    }

    let tx = conn.unchecked_transaction()?;
    // 微秒值在前端可精确表示。同一时刻连续删除或系统时钟回拨时仍按操作顺序撤销。
    let undo_id: i64 = tx.query_row(
        "SELECT max(?1, coalesce((SELECT max(batch_id) FROM deleted_history), 0) + 1,
                       coalesce((SELECT max(batch_id) FROM temp.deleted_session_history), 0) + 1)",
        [chrono::Utc::now().timestamp_micros()],
        |row| row.get(0),
    )?;
    let expires_at = now_ms() + UNDO_MS;
    let (columns, source) = history_columns(&tx)?;
    let insert = format!(
        "INSERT INTO deleted_history (batch_id,expires_at,entry_id,entry_tags,{columns})
         SELECT ?1,?2,h.id,(SELECT json_group_array(tag) FROM entry_tags WHERE entry_id=h.id),{source}"
    );
    let count = if selection.is_none() {
        tx.execute(
            &format!(
                "{insert} FROM clipboard_history h WHERE h.is_pinned=0
             AND NOT EXISTS (SELECT 1 FROM entry_tags WHERE entry_id=h.id)"
            ),
            params![undo_id, expires_at],
        )?
    } else {
        let json = serde_json::to_string(&stored).map_err(|e| AppError::Internal(e.to_string()))?;
        let copied = tx.execute(
            &format!(
                "{insert} FROM json_each(?3) selected CROSS JOIN clipboard_history h
             WHERE h.id=json_extract(selected.value,'$.id')
               AND h.created_at=json_extract(selected.value,'$.createdAt')
               AND h.is_pinned=json_extract(selected.value,'$.isPinned')"
            ),
            params![undo_id, expires_at, json],
        )?;
        if copied != stored.len() {
            return Err(selection_changed());
        }
        copied
    };
    if count == 0 && temporary.is_empty() {
        return Ok(None);
    }
    let total = count + temporary.len();
    let mut identities = HashSet::with_capacity(total);
    if !temporary.is_empty() {
        // 临时表与磁盘表共用事务，退出后临时内容随连接消失。
        let mut save = tx.prepare(
            "INSERT INTO temp.deleted_session_history (batch_id,expires_at,entry) VALUES (?1,?2,?3)",
        )?;
        for entry in temporary {
            let json = serde_json::to_string(entry).map_err(|e| AppError::Internal(e.to_string()))?;
            save.execute(params![undo_id, expires_at, json])?;
            identities.insert(EntryIdentity::from_entry(entry));
        }
    }
    tx.execute(
        "DELETE FROM entry_tags WHERE entry_id IN (SELECT entry_id FROM deleted_history WHERE batch_id=?)",
        [undo_id],
    )?;
    {
        let mut delete = tx.prepare(
            "DELETE FROM clipboard_history WHERE id IN (SELECT entry_id FROM deleted_history WHERE batch_id=?)
             RETURNING id,created_at",
        )?;
        let mut rows = delete.query([undo_id])?;
        while let Some(row) = rows.next()? {
            identities.insert(EntryIdentity {
                id: row.get(0)?,
                created_at: row.get(1)?,
            });
        }
    }
    let deleted = PendingHistoryDeletion {
        undo_id,
        count: identities.len(),
        expires_at,
    };
    if deleted.count != total {
        return Err(selection_changed());
    }
    tx.commit()?;
    session.retain(|entry| !identities.contains(&EntryIdentity::from_entry(entry)));
    Ok(Some(DeletedHistory {
        pending: deleted,
        identities,
    }))
}

pub(crate) fn next_expiry(conn: &Connection, now: i64) -> AppResult<Option<i64>> {
    let (first, last): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT min(deadline),max(deadline) FROM (
             SELECT min(expires_at) AS deadline FROM deleted_history
             UNION ALL SELECT max(expires_at) FROM deleted_history
             UNION ALL SELECT expires_at FROM temp.deleted_session_history
         )",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if last.is_some_and(|time| time > now + UNDO_MS) {
        return Ok(Some(now));
    }
    Ok(first)
}

// 每次只处理一批，调用方会在两批之间释放数据库锁。
pub(crate) fn expire_deletions(conn: &Connection, root: &Path, now: i64) -> AppResult<usize> {
    let tx = conn.unchecked_transaction()?;
    let batch: Option<i64> = tx
        .query_row(
            "SELECT batch_id FROM deleted_history WHERE expires_at <= ?1 OR expires_at > ?2
         UNION ALL
         SELECT batch_id FROM temp.deleted_session_history WHERE expires_at <= ?1 OR expires_at > ?2
         LIMIT 1",
            params![now, now + UNDO_MS],
            |row| row.get(0),
        )
        .optional()?;
    let Some(batch) = batch else { return Ok(0) };
    let temporary = tx.execute(
        "DELETE FROM temp.deleted_session_history WHERE rowid IN (
            SELECT rowid FROM temp.deleted_session_history WHERE batch_id=?1 LIMIT ?2
         )",
        params![batch, EXPIRY_BATCH_SIZE],
    )?;
    let mut files = HashSet::new();
    let mut expired = 0;
    let attachments = root.join("attachments");
    {
        let limit = EXPIRY_BATCH_SIZE - temporary;
        tx.execute(
            "DELETE FROM history_copies WHERE (entry_id,entry_created_at) IN (
                 SELECT entry_id,created_at FROM deleted_history WHERE batch_id=?1 ORDER BY id LIMIT ?2
             )",
            params![batch, limit],
        )?;
        let mut delete = tx.prepare(
            "DELETE FROM deleted_history WHERE id IN (
                 SELECT id FROM deleted_history WHERE batch_id=?1 ORDER BY id LIMIT ?2
             ) RETURNING CASE WHEN is_external=1 OR content_type IN ('image','video','file','audio')
                              THEN content END, html_content",
        )?;
        let mut rows = delete.query(params![batch, limit])?;
        while let Some(row) = rows.next()? {
            expired += 1;
            let content: Option<String> = row.get(0)?;
            let html: Option<String> = row.get(1)?;
            if content.is_none() && html.is_none() {
                continue;
            }
            let Ok(paths) = SqliteClipboardRepository::attachment_paths(
                content.as_deref().unwrap_or(""),
                html.as_deref(),
                content.is_some(),
                |path| crate::database::managed_attachment(path, &attachments),
            ) else {
                // 读不出路径时由每日附件核对处理，不能阻止同批记录到期。
                continue;
            };
            files.extend(paths);
        }
    }
    if !files.is_empty() {
        SqliteClipboardRepository::queue_attachment_deletions(
            &tx,
            &files.into_iter().collect::<Vec<_>>(),
            now,
        )?;
    }
    if temporary + expired == EXPIRY_BATCH_SIZE {
        // 一次删除开始清理后，即使时钟回拨也不能只撤销剩下的一部分。
        // 每个表只改一行，查询和清理都按整个 batch_id 判断到期。
        for table in ["deleted_history", "temp.deleted_session_history"] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET expires_at=0 WHERE rowid=(
                    SELECT rowid FROM {table} WHERE batch_id=? LIMIT 1)"
                ),
                [batch],
            )?;
        }
    }
    tx.commit()?;
    Ok(temporary + expired)
}

// 先固定恢复目标再插入，避免同一批中本来就独立的记录相互合并。
fn restore_targets(tx: &Connection, deletion: &PendingHistoryDeletion) -> AppResult<()> {
    let deleted_at = deletion.expires_at - UNDO_MS;
    let recaptured: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM clipboard_history WHERE sort_at >= ?1 AND created_at >= ?1)",
        [deleted_at],
        |row| row.get(0),
    )?;
    if recaptured {
        tx.execute(
            "WITH recent AS MATERIALIZED (
                SELECT id,content_type,dewclip_decode(content) AS body,
                       html_content IS NULL AS plain,
                       CASE WHEN html_content IS NOT NULL THEN dewclip_decode(html_content) END AS html
                FROM clipboard_history WHERE sort_at >= ?1 AND created_at >= ?1
             )
             INSERT INTO temp.history_restore_targets
             SELECT d.id,max(r.id),1 FROM deleted_history d JOIN recent r
               ON r.content_type=d.content_type AND r.body=dewclip_decode(d.content)
              AND ((r.plain AND d.html_content IS NULL) OR
                   (d.html_content IS NOT NULL AND r.html=dewclip_decode(d.html_content)))
             WHERE d.batch_id=?2 GROUP BY d.id",
            params![deleted_at, deletion.undo_id],
        )?;
    }
    // 分配新编号时也要避开同一批里尚未恢复的原编号。
    tx.execute(
        "WITH largest AS (
             SELECT max(coalesce((SELECT max(id) FROM clipboard_history),0),
                        coalesce((SELECT max(entry_id) FROM deleted_history WHERE batch_id=?1),0)) AS value
         )
         INSERT INTO temp.history_restore_targets
         SELECT d.id,CASE WHEN h.id IS NULL THEN d.entry_id ELSE largest.value + d.id END,0
         FROM deleted_history d CROSS JOIN largest LEFT JOIN clipboard_history h ON h.id=d.entry_id
         WHERE d.batch_id=?1 AND NOT EXISTS (
             SELECT 1 FROM temp.history_restore_targets WHERE deleted_id=d.id
         )",
        [deletion.undo_id],
    )?;
    Ok(())
}

fn restore_tags_and_metadata(repo: &SqliteClipboardRepository, tx: &Connection) -> AppResult<()> {
    tx.execute(
        "INSERT INTO entry_tags (entry_id,tag)
         SELECT t.target_id,j.value FROM temp.history_restore_targets t
         JOIN deleted_history d ON d.id=t.deleted_id, json_each(d.entry_tags) j
         WHERE d.entry_tags <> '[]'
         ON CONFLICT(entry_id,tag) DO NOTHING",
        [],
    )?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.history_restore_targets WHERE merged)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    // 旧库的两份标签可能不同。合并时保留两边的并集，单独恢复时原样保留。
    tx.execute(
        "INSERT INTO entry_tags (entry_id,tag)
         SELECT t.target_id,j.value FROM temp.history_restore_targets t
         JOIN deleted_history d ON d.id=t.deleted_id, json_each(d.tags) j WHERE t.merged
         UNION
         SELECT t.target_id,j.value FROM temp.history_restore_targets t
         JOIN clipboard_history h ON h.id=t.target_id, json_each(h.tags) j WHERE t.merged
         ON CONFLICT(entry_id,tag) DO NOTHING",
        [],
    )?;
    tx.execute(
        "UPDATE clipboard_history AS h SET
             is_pinned=max(h.is_pinned,m.pinned),
             pinned_order=CASE WHEN h.is_pinned THEN h.pinned_order
                               WHEN m.pinned THEN m.pin_order ELSE h.pinned_order END,
             note=CASE WHEN m.notes IS NULL THEN h.note
                       WHEN h.note='' THEN m.notes ELSE h.note || char(10) || m.notes END,
             tags=(SELECT json_group_array(tag) FROM entry_tags WHERE entry_id=h.id),
             tags_updated_at=max(h.tags_updated_at,m.tags_updated),
             use_count=h.use_count+m.uses, last_used_at=max(h.last_used_at,m.last_used),
             ocr_text=coalesce(h.ocr_text,m.ocr)
         FROM (
             SELECT t.target_id, max(d.is_pinned) AS pinned,
                    max(d.pinned_order) FILTER (WHERE d.is_pinned) AS pin_order,
                    group_concat(nullif(d.note,''),char(10)) FILTER (WHERE d.note<>c.note) AS notes,
                    max(d.tags_updated_at) AS tags_updated, sum(d.use_count) AS uses,
                    max(d.last_used_at) AS last_used, max(d.ocr_text) AS ocr
             FROM temp.history_restore_targets t JOIN deleted_history d ON d.id=t.deleted_id
             JOIN clipboard_history c ON c.id=t.target_id WHERE t.merged GROUP BY t.target_id
         ) AS m WHERE h.id=m.target_id",
        [],
    )?;
    let protected: Vec<i64> = tx
        .prepare(
            "SELECT DISTINCT t.target_id FROM temp.history_restore_targets t
         JOIN entry_tags e ON e.entry_id=t.target_id WHERE t.merged
         AND e.tag COLLATE NOCASE IN (SELECT value FROM json_each(?))",
        )?
        .query_map(
            [serde_json::to_string(crate::database::SENSITIVE_TAGS).unwrap()],
            |r| r.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    for id in protected {
        repo.encrypt_entry_with_conn(tx, id)?;
    }
    Ok(())
}

fn restore_session_entry(
    session: &mut VecDeque<ClipboardEntry>,
    entry: ClipboardEntry,
    recaptured: &HashSet<EntryIdentity>,
) -> EntryIdentity {
    if let Some(current) = session.iter_mut().find(|current| {
        recaptured.contains(&EntryIdentity::from_entry(current))
            && current.content_type == entry.content_type
            && current.content == entry.content
            && current.html_content == entry.html_content
    }) {
        if entry.is_pinned && !current.is_pinned {
            current.is_pinned = true;
            current.pinned_order = entry.pinned_order;
        }
        for tag in entry.tags {
            if !current.tags.contains(&tag) {
                current.tags.push(tag);
            }
        }
        if !entry.note.is_empty() && current.note != entry.note {
            if !current.note.is_empty() {
                current.note.push('\n');
            }
            current.note.push_str(&entry.note);
        }
        current.use_count = current.use_count.saturating_add(entry.use_count);
        current.last_used_at = current.last_used_at.max(entry.last_used_at);
        current.ocr_text = current.ocr_text.take().or(entry.ocr_text);
        return EntryIdentity::from_entry(current);
    }
    let identity = EntryIdentity::from_entry(&entry);
    let at = session.partition_point(|current| current.id > entry.id);
    session.insert(at, entry);
    identity
}

pub(crate) fn undo_deletion(
    repo: &SqliteClipboardRepository,
    conn: &Connection,
    session: &mut VecDeque<ClipboardEntry>,
    undo_id: Option<i64>,
) -> AppResult<RestoredHistory> {
    repo.ensure_history_functions(conn)?;
    let tx = conn.unchecked_transaction()?;
    let deletion =
        pending(&tx, undo_id, now_ms())?.ok_or_else(|| AppError::Validation(UNDO_EXPIRED.into()))?;
    let id = deletion.undo_id;
    let mut temporary = Vec::new();
    {
        let mut stmt =
            tx.prepare("DELETE FROM temp.deleted_session_history WHERE batch_id=? RETURNING entry")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let json: String = row.get(0)?;
            temporary
                .push(serde_json::from_str(&json).map_err(|error| AppError::Database(error.to_string()))?);
        }
    }
    let mut identities = Vec::with_capacity(deletion.count);
    if temporary.len() < deletion.count {
        restore_targets(&tx, &deletion)?;
        let (columns, source) = history_columns(&tx)?;
        tx.execute(
            &format!(
                "INSERT INTO clipboard_history (id,{columns})
             SELECT t.target_id,{source} FROM temp.history_restore_targets t
             JOIN deleted_history h ON h.id=t.deleted_id WHERE NOT t.merged"
            ),
            [],
        )?;
        restore_tags_and_metadata(repo, &tx)?;
        super::copies::restore(&tx)?;
        let mut stmt = tx.prepare(
            "SELECT h.id,h.created_at FROM temp.history_restore_targets t
             JOIN clipboard_history h ON h.id=t.target_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(EntryIdentity {
                id: row.get(0)?,
                created_at: row.get(1)?,
            })
        })?;
        for row in rows {
            identities.push(row?);
        }
        tx.execute("DELETE FROM temp.history_restore_targets", [])?;
        let restored = tx.execute("DELETE FROM deleted_history WHERE batch_id=?", [id])?;
        if restored != identities.len() || restored + temporary.len() != deletion.count {
            return Err(selection_changed());
        }
    }
    let next = pending(&tx, None, now_ms())?;
    tx.commit()?;
    if !temporary.is_empty() {
        let recaptured = session
            .iter()
            .filter(|entry| entry.id < 0 && entry.created_at >= deletion.expires_at - UNDO_MS)
            .map(EntryIdentity::from_entry)
            .collect();
        for entry in temporary {
            identities.push(restore_session_entry(session, entry, &recaptured));
        }
    }
    Ok(RestoredHistory {
        count: deletion.count,
        next,
        identities,
    })
}
