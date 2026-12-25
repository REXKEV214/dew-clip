use super::ClipboardEntry;
use rusqlite::{params, Connection, Result};

const SLOT_MS: i64 = 900_000;

// 同一时段取最近的复制时间和应用名。首次时间单独保留，撤销合并时取较早的那次。
const MERGE: &str = "ON CONFLICT(entry_id,entry_created_at,slot,source_key) DO UPDATE SET
    source_app=CASE WHEN excluded.copied_at >= copied_at OR copied_at IS NULL
                    THEN excluded.source_app ELSE source_app END,
    copied_at=CASE WHEN excluded.copied_at > copied_at OR copied_at IS NULL
                   THEN excluded.copied_at ELSE copied_at END,
    first_copied_at=CASE WHEN excluded.first_copied_at < first_copied_at OR first_copied_at IS NULL
                         THEN excluded.first_copied_at ELSE first_copied_at END";

pub(crate) fn ensure_schema(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_copies (
            entry_id INTEGER NOT NULL,
            entry_created_at INTEGER NOT NULL,
            slot INTEGER NOT NULL,
            source_key TEXT NOT NULL,
            source_app TEXT NOT NULL,
            copied_at INTEGER,
            first_copied_at INTEGER,
            PRIMARY KEY(entry_id,entry_created_at,slot,source_key)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS idx_copies_source_time ON history_copies(source_key,copied_at DESC,entry_id DESC);
         CREATE INDEX IF NOT EXISTS idx_copies_time ON history_copies(copied_at DESC,entry_id DESC);
         CREATE INDEX IF NOT EXISTS idx_copies_first ON history_copies(first_copied_at DESC,entry_id DESC)
             WHERE first_copied_at IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_copies_source_first ON history_copies(source_key,first_copied_at DESC,entry_id DESC)
             WHERE first_copied_at IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_history_copy_owner ON clipboard_history(id,created_at,is_pinned,source_app_path,source_app);
         CREATE INDEX IF NOT EXISTS idx_deleted_copy_owner ON deleted_history(entry_id,created_at);",
    )?;
    // 旧版也能增删历史并复用编号。只按不同的归属检查，避免每次启动都扫描大段正文。
    tx.execute_batch(
        "WITH orphans AS MATERIALIZED (
             SELECT entry_id,entry_created_at FROM history_copies
             EXCEPT SELECT id,created_at FROM clipboard_history INDEXED BY idx_history_copy_owner
             EXCEPT SELECT entry_id,created_at FROM deleted_history
             ORDER BY entry_id,entry_created_at
         )
         DELETE FROM history_copies WHERE (entry_id,entry_created_at) IN (SELECT * FROM orphans);",
    )?;
    // 应用路径在采集时已规范化。+source_key 让 SQLite 按记录身份查找，避免每条都遍历整个应用的复制。
    tx.execute(&format!(
        "WITH sources AS (
             SELECT id,created_at,sort_at,use_count,source_app,
                    coalesce(nullif(rtrim(trim(source_app_path),'/'),''),
                        CASE WHEN trim(source_app) IN ('Unknown','macOS App') THEN '' ELSE trim(source_app) END) AS key,
                    last_used_at=0 AND is_pinned=0 AND is_external=0 AS can_infer
             FROM clipboard_history INDEXED BY idx_history_copy_owner
         ), missing AS MATERIALIZED (
             SELECT * FROM sources h WHERE NOT EXISTS (
                 SELECT 1 FROM history_copies c
                 WHERE c.entry_id=h.id AND c.entry_created_at=h.created_at AND +c.source_key=h.key
             )
         )
         INSERT INTO history_copies(entry_id,entry_created_at,slot,source_key,source_app,copied_at,first_copied_at)
         SELECT id,created_at,created_at/{SLOT_MS},
                CASE WHEN use_count=0 THEN key ELSE '' END,
                CASE WHEN use_count=0 AND key<>'' THEN source_app ELSE '' END,created_at,created_at
         FROM missing h WHERE NOT EXISTS (
             SELECT 1 FROM history_copies c WHERE c.entry_id=h.id AND c.entry_created_at=h.created_at
                 AND c.first_copied_at IS NOT NULL
         )
         UNION ALL
         SELECT id,created_at,CASE WHEN can_infer THEN sort_at/{SLOT_MS} ELSE -1 END,key,
                CASE WHEN key<>'' THEN source_app ELSE '' END,CASE WHEN can_infer THEN sort_at END,NULL
         FROM missing WHERE use_count>0
         {MERGE}"), [])?;
    tx.commit()
}

pub(super) fn source_key(entry: &ClipboardEntry) -> &str {
    let path = entry
        .source_app_path
        .as_deref()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/');
    if !path.is_empty() {
        return path;
    }
    match entry.source_app.trim() {
        "Unknown" | "macOS App" => "",
        name => name,
    }
}

pub(super) fn save(conn: &Connection, id: i64, entry: &ClipboardEntry) -> Result<()> {
    let created = if entry.created_at > 0 {
        entry.created_at
    } else {
        entry.timestamp
    };
    let key = source_key(entry);
    let name = if key.is_empty() {
        ""
    } else {
        &entry.source_app
    };
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT INTO history_copies(entry_id,entry_created_at,slot,source_key,source_app,copied_at,first_copied_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7) {MERGE}"
    ))?;
    let mut record = |time: i64, first: bool| {
        stmt.execute(params![
            id,
            created,
            time.div_euclid(SLOT_MS),
            key,
            name,
            time,
            first.then_some(time)
        ])
    };
    if entry.id <= 0 {
        record(created, true)?;
    }
    // 置顶时的 timestamp 是操作时间。临时记录只保留最后来源以及首尾两次复制时间。
    let copied = entry.session_copied_at.unwrap_or(entry.timestamp);
    if entry.id > 0 || (entry.id < 0 && copied != created) {
        record(copied, false)?;
    }
    Ok(())
}

pub(super) fn restore(conn: &Connection) -> Result<()> {
    // 原编号未变时，撤销不需要搬动复制记录。改号和合并都以恢复后的完整身份为准。
    conn.execute(&format!(
        "INSERT INTO history_copies(entry_id,entry_created_at,slot,source_key,source_app,copied_at,first_copied_at)
         SELECT h.id,h.created_at,c.slot,c.source_key,c.source_app,c.copied_at,c.first_copied_at
         FROM temp.history_restore_targets t
         JOIN deleted_history d ON d.id=t.deleted_id
         JOIN clipboard_history h ON h.id=t.target_id
         JOIN history_copies c ON c.entry_id=d.entry_id AND c.entry_created_at=d.created_at
         WHERE (d.entry_id,d.created_at)<>(h.id,h.created_at) {MERGE}"
    ), [])?;
    // 多条被删除的记录可合到同一次新复制。只比较这些目标的首次时间，毫秒相同按来源键取一行。
    conn.execute(
        "WITH targets AS (
             SELECT DISTINCT target_id FROM temp.history_restore_targets WHERE merged
         ), ranked AS (
             SELECT c.entry_id,c.entry_created_at,c.slot,c.source_key,
                    row_number() OVER (PARTITION BY c.entry_id,c.entry_created_at
                                       ORDER BY c.first_copied_at,c.source_key,c.slot) AS position
             FROM targets t JOIN clipboard_history h ON h.id=t.target_id
             JOIN history_copies c ON c.entry_id=h.id AND c.entry_created_at=h.created_at
             WHERE c.first_copied_at IS NOT NULL
         )
         UPDATE history_copies SET first_copied_at=NULL
         WHERE (entry_id,entry_created_at,slot,source_key) IN (
             SELECT entry_id,entry_created_at,slot,source_key FROM ranked WHERE position>1
         )",
        [],
    )?;
    conn.execute(
        "DELETE FROM history_copies WHERE (entry_id,entry_created_at) IN (
             SELECT d.entry_id,d.created_at FROM temp.history_restore_targets t
             JOIN deleted_history d ON d.id=t.deleted_id
             JOIN clipboard_history h ON h.id=t.target_id
             WHERE (d.entry_id,d.created_at)<>(h.id,h.created_at)
         )",
        [],
    )?;
    Ok(())
}
