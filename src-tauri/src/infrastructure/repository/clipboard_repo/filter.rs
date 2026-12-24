use super::{copies::source_key, ClipboardEntry, SqliteClipboardRepository, HISTORY_READABLE};
use crate::domain::models::MatchedCopy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum DateField {
    #[default]
    Copied,
    First,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryFilter {
    pub source_key: Option<String>,
    #[serde(default)]
    pub date_field: DateField,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySource {
    pub source_key: String,
    pub source_app: String,
    pub source_app_path: Option<String>,
    pub count: usize,
    pub copied_at: Option<i64>,
}

fn app_path(key: &str) -> Option<String> {
    key.starts_with('/').then(|| key.to_owned())
}

impl HistoryFilter {
    pub fn active(&self) -> bool {
        self.source_key.is_some() || self.from.is_some() || self.to.is_some()
    }

    pub(super) fn session_match(&self, entry: &ClipboardEntry) -> Option<MatchedCopy> {
        let key = source_key(entry);
        if self
            .source_key
            .as_deref()
            .is_some_and(|source| source != key)
        {
            return None;
        }
        let latest = entry.session_copied_at.unwrap_or(entry.timestamp);
        let time = [
            Some(entry.created_at),
            (self.date_field == DateField::Copied).then_some(latest),
        ]
        .into_iter()
        .flatten()
        .filter(|&time| {
            self.from.is_none_or(|start| time >= start) && self.to.is_none_or(|end| time < end)
        })
        .max()?;
        Some(MatchedCopy {
            source_app: if key.is_empty() {
                String::new()
            } else {
                entry.source_app.clone()
            },
            source_app_path: app_path(key),
            copied_at: Some(time),
        })
    }

    pub(super) fn sort_key(item: &ClipboardEntry) -> (bool, i64, i64, i64) {
        let original = if item.created_at == 0 {
            item.timestamp
        } else {
            item.created_at
        };
        let time = item
            .matched_copy
            .as_ref()
            .and_then(|hit| hit.copied_at)
            .unwrap_or(original);
        (
            item.is_pinned,
            if item.is_pinned { item.pinned_order } else { 0 },
            time,
            item.id,
        )
    }

    pub(super) fn list_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardEntry> {
        let mut entry = SqliteClipboardRepository::list_row(row)?;
        entry.matched_copy = Some(MatchedCopy {
            source_app: row.get(18)?,
            source_app_path: app_path(row.get_ref(19)?.as_str()?),
            copied_at: row.get(20)?,
        });
        Ok(entry)
    }

    // 每条记录只选同时符合来源和日期的最近一次复制。置顶先查，其他记录沿时间索引
    // 读取到本页末尾即可。没有复制时间的旧记录只在单选应用时参与排序。
    pub(super) fn page_sql(
        &self,
        conn: &rusqlite::Connection,
        columns: &str,
        predicate: &str,
        ocr_join: &str,
        ocr_flag: &str,
    ) -> rusqlite::Result<String> {
        let first = self.date_field == DateField::First;
        let time = if first {
            "entry_created_at"
        } else {
            "copied_at"
        };
        let criteria = |prefix: &str| {
            let mut conditions = vec![
                self.source_key
                    .as_ref()
                    .map_or("?8 IS NULL".into(), |_| format!("{prefix}source_key=?8")),
                self.from
                    .map_or("?9 IS NULL".into(), |_| format!("{prefix}{time}>=?9")),
                self.to
                    .map_or("?10 IS NULL".into(), |_| format!("{prefix}{time}<?10")),
            ];
            if first {
                conditions.push(format!("{prefix}is_first=1"));
            }
            conditions.join(" AND ")
        };
        let condition = criteria("c.");
        // 加一元 + 时只用归属主键查一条记录，避免遍历整个应用或日期范围。
        let pin_condition = criteria("+c.");
        // 同一来源在每个时段最多一行。首次记录只需在同一归属的首次标记里消除撤销合并产生的重复。
        let newer = if first {
            "history_copies INDEXED BY idx_copies_first WHERE is_first=1
             AND (copied_at,source_key)>(c.copied_at,c.source_key) AND (?8 IS NULL OR source_key=?8)"
        } else if self.source_key.is_some() {
            "history_copies WHERE slot>c.slot AND +source_key=?8 AND (?10 IS NULL OR copied_at<?10)"
        } else {
            "history_copies WHERE slot>=c.slot AND (copied_at,source_key)>(c.copied_at,c.source_key)
             AND (?10 IS NULL OR copied_at<?10)"
        };
        let eligible = format!(
            "ch.id=c.entry_id AND ch.created_at=c.entry_created_at
             AND NOT EXISTS (
                 SELECT 1 FROM {newer} AND entry_id=c.entry_id AND entry_created_at=c.entry_created_at
             ) AND {predicate}"
        );
        let fields = format!(
            "c.entry_id AS match_id,c.slot AS match_slot,c.source_key AS app_key,
             c.{time} AS copy_time,{ocr_flag} AS ocr"
        );
        let regular =
            "history_copies c CROSS JOIN clipboard_history ch INDEXED BY idx_history_copy_owner";
        // 同一快照里先检查是否有未知时间，避免只有已知时间时也跑合并排序。
        let include_unknown = !first && self.from.is_none() && self.to.is_none() &&
            conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM history_copies WHERE source_key=?1 AND copied_at IS NULL)")?
                .query_row([self.source_key.as_deref()], |row| row.get::<_, bool>(0))?;
        let unknown = if include_unknown {
            format!(
                "UNION ALL SELECT {fields},coalesce(nullif(ch.created_at,0),ch.sort_at) AS display_time FROM {regular} {ocr_join}
                 WHERE c.copied_at IS NULL AND {condition} AND ch.is_pinned=0 AND {eligible}"
            )
        } else {
            String::new()
        };
        Ok(format!(
            "WITH page AS MATERIALIZED (
                 SELECT * FROM (
                     SELECT {fields},coalesce(c.{time},nullif(ch.created_at,0),ch.sort_at) AS display_time
                     FROM clipboard_history ch INDEXED BY idx_history_display_order
                     CROSS JOIN history_copies c {ocr_join}
                     WHERE ch.is_pinned=1 AND {pin_condition} AND {eligible}
                     ORDER BY ch.pinned_order DESC,display_time DESC,ch.id DESC
                 )
                 UNION ALL
                 SELECT * FROM (
                     SELECT {fields},c.{time} AS display_time FROM {regular} {ocr_join}
                     WHERE c.{time} IS NOT NULL AND {condition} AND ch.is_pinned=0 AND {eligible}
                     {unknown}
                     ORDER BY display_time DESC,match_id DESC
                 )
                 LIMIT ?5 OFFSET ?6
             )
             SELECT {columns},page.ocr,
                    (SELECT source_app FROM history_copies WHERE entry_id=ch.id AND entry_created_at=ch.created_at
                         AND slot=page.match_slot AND source_key=page.app_key),
                    page.app_key,page.copy_time
             FROM page CROSS JOIN clipboard_history ch WHERE ch.id=page.match_id
             ORDER BY is_pinned DESC,CASE WHEN is_pinned THEN pinned_order ELSE 0 END DESC,
                      page.display_time DESC,ch.id DESC"
        ))
    }
}

impl SqliteClipboardRepository {
    pub fn history_sources<'a>(
        &self,
        session: impl Iterator<Item = &'a ClipboardEntry>,
    ) -> crate::error::AppResult<Vec<HistorySource>> {
        let guard = self.reader.lock().unwrap();
        self.ensure_history_functions(&guard)?;
        let conn = guard.unchecked_transaction()?;
        let encoded = super::super::migrations::encoded_history_filter();
        // SQLite 的单个 max 同时选出对应行的名称。同一路径换过语言时显示最近的名称。
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT c.source_key,c.source_app,count(DISTINCT c.entry_id),max(c.copied_at)
             FROM clipboard_history ch INDEXED BY idx_history_copy_owner CROSS JOIN history_copies c
               ON ch.id=c.entry_id AND ch.created_at=c.entry_created_at
             WHERE c.source_key<>'' AND ch.id NOT IN (
                SELECT id FROM clipboard_history WHERE {encoded} AND NOT ({HISTORY_READABLE})
             ) GROUP BY c.source_key"
        ))?;
        let mut sources: HashMap<String, HistorySource> = stmt
            .query_map([], |row| {
                let key: String = row.get(0)?;
                Ok((
                    key.clone(),
                    HistorySource {
                        source_app_path: app_path(&key),
                        source_key: key,
                        source_app: row.get(1)?,
                        count: row.get(2)?,
                        copied_at: row.get(3)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for entry in session {
            let key = source_key(entry);
            if key.is_empty() {
                continue;
            }
            let time = entry.session_copied_at.unwrap_or(entry.timestamp);
            let source = sources
                .entry(key.to_owned())
                .or_insert_with(|| HistorySource {
                    source_key: key.to_owned(),
                    source_app_path: app_path(key),
                    source_app: entry.source_app.clone(),
                    count: 0,
                    copied_at: None,
                });
            source.count += 1;
            if source.copied_at.is_none_or(|latest| time > latest) {
                source.copied_at = Some(time);
                source.source_app.clone_from(&entry.source_app);
            }
        }
        let mut sources: Vec<_> = sources.into_values().collect();
        sources.sort_by(|a, b| {
            b.copied_at
                .cmp(&a.copied_at)
                .then_with(|| a.source_key.cmp(&b.source_key))
        });
        Ok(sources)
    }
}
