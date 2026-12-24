use super::{failure, Result, ARCHIVE_ROOT, DB};
use crate::database::{
    has_sensitive_tag, is_managed_setting, is_sensitive_key, WAKE_HOTKEY_MIGRATED,
};
use crate::infrastructure::{
    encryption,
    repository::{clipboard_repo::SqliteClipboardRepository, migrations},
};
use crate::services::updater;
use rusqlite::{functions::FunctionFlags, Connection, OpenFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(super) fn read(path: &Path) -> Result<Connection> {
    Ok(crate::database::open_read_only(path)?)
}

pub(super) fn schema(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })?,
    )
}

pub(super) fn verify(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA trusted_schema=OFF")?;
    let invalid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger')
         OR EXISTS(SELECT 1 FROM pragma_table_list WHERE type IN ('virtual','shadow','view'))",
        [],
        |r| r.get(0),
    )?;
    if invalid || conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err(failure("backup_invalid"));
    }
    Ok(())
}

fn internal(key: &str) -> bool {
    is_managed_setting(key) || updater::is_internal_setting(key)
}

pub(super) fn counts(conn: &Connection, table: &str) -> Result<BTreeMap<String, i64>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT content_type,count(*) FROM {table} GROUP BY content_type"
    ))?;
    let counts = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(counts)
}

// Copy only application data into a fresh database. The destination never inherits
// deleted SQLite pages, unknown tables, triggers, or attachment cleanup jobs.
pub(super) fn portable_database(snapshot: &Path, destination: &Path) -> Result<i64> {
    let input = Connection::open_with_flags(snapshot, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    input.busy_timeout(crate::database::DB_BUSY_TIMEOUT)?;
    verify(&input)?;
    let version = schema(&input)?;
    if !(1..=super::SCHEMA_VERSION).contains(&version) {
        return Err(failure("backup_schema"));
    }
    migrations::migrate_storage(&input)?;
    drop(input);
    let mut out = Connection::open(destination)?;
    out.busy_timeout(crate::database::DB_BUSY_TIMEOUT)?;
    migrations::migrate_storage(&out)?;
    out.execute_batch("PRAGMA trusted_schema=OFF")?;
    out.execute(
        "ATTACH DATABASE ? AS incoming",
        [snapshot.to_str().ok_or_else(|| failure("backup_invalid"))?],
    )?;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    out.create_scalar_function("portable_setting", 1, flags, |ctx| {
        let key: String = ctx.get(0)?;
        Ok(!internal(&key) && !is_sensitive_key(&key))
    })?;
    out.create_scalar_function("protected_value", 1, flags, |ctx| {
        Ok(ctx.get::<Option<String>>(0)?.is_some_and(|s| {
            encryption::is_encrypted_value(&s) && !encryption::is_escaped_literal(&s)
        }))
    })?;
    out.create_scalar_function("sensitive_tag", 1, flags, |ctx| {
        Ok(has_sensitive_tag(&[ctx.get(0)?]))
    })?;
    let tx = out.transaction()?;
    let mut skipped = 0;
    for (table, filter) in [
        ("settings", "portable_setting(key)"),
        ("clipboard_history", "NOT protected_value(content) AND NOT protected_value(html_content)
            AND NOT protected_value(preview) AND NOT EXISTS(SELECT 1 FROM json_each(tags) WHERE sensitive_tag(value))
            AND NOT EXISTS(SELECT 1 FROM incoming.entry_tags e WHERE e.entry_id=s.id AND sensitive_tag(e.tag))"),
        ("favorites", "is_encrypted=0 AND NOT EXISTS(SELECT 1 FROM incoming.favorite_meta m,
            json_each(m.tags) j WHERE m.favorite_id=s.id AND m.favorite_created_at=s.created_at AND sensitive_tag(j.value))"),
        ("saved_tags", "1"),
        ("entry_tags", "entry_id IN (SELECT id FROM main.clipboard_history)"),
        ("history_copies", "EXISTS(SELECT 1 FROM main.clipboard_history h
             WHERE h.id=s.entry_id AND h.created_at=s.entry_created_at)"),
        ("favorite_meta", "EXISTS(SELECT 1 FROM main.favorites f WHERE f.id=s.favorite_id AND f.created_at=s.favorite_created_at)"),
    ] {
        let mut statement = tx.prepare(&format!("PRAGMA main.table_info({table})"))?;
        let names = statement.query_map([], |r| r.get::<_,String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?.join(",");
        tx.execute(&format!("DELETE FROM main.{table}"), [])?;
        let kept = tx.execute(&format!("INSERT INTO main.{table} ({names}) SELECT {names} FROM incoming.{table} s WHERE {filter}"), [])?;
        if matches!(table, "clipboard_history" | "favorites") {
            skipped += tx.query_row(&format!("SELECT count(*) FROM incoming.{table}"), [], |r| r.get::<_,i64>(0))? - kept as i64;
        }
    }
    tx.commit()?;
    verify(&out)?;
    Ok(skipped)
}

pub(super) fn rewrite(database: &Path, source: &Path, target: &Path) -> Result<()> {
    super::super::data_directory::rewrite_database(
        database,
        source,
        target,
        &|value| {
            if encryption::is_escaped_literal(value) {
                encryption::decrypt_stored_value(value)
            } else {
                Err("backup_invalid".into())
            }
        },
        &|value| Ok(encryption::encode_plain_for_storage(value)),
    )?;
    Ok(())
}

fn attachment_name(path: &Path, attachments: &Path) -> Option<PathBuf> {
    // 旧数据库里可能仍是迁移前的目录。
    let owned = path.strip_prefix(attachments).ok().or_else(|| {
        path.ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name.eq_ignore_ascii_case("attachments")))
            .and_then(|dir| path.strip_prefix(dir).ok())
    })?;
    let name = owned.to_str().filter(|name| super::safe_relative(name))?;
    Some(Path::new("attachments").join(name))
}

pub(super) fn media(
    conn: &Connection,
    root: &Path,
    excluded_by: Option<&Path>,
) -> Result<BTreeSet<PathBuf>> {
    if let Some(exported) = excluded_by {
        conn.execute(
            "ATTACH DATABASE ? AS exported",
            [exported.to_str().ok_or_else(|| failure("backup_invalid"))?],
        )?;
    }
    let mut files = BTreeSet::new();
    let attachments = root.join("attachments");
    if excluded_by.is_some() {
        let mut pending = conn.prepare("SELECT path FROM main.pending_attachment_deletions")?;
        for path in pending.query_map([], |row| row.get::<_, String>(0))? {
            if let Some(name) = attachment_name(Path::new(&path?), &attachments) {
                files.insert(name);
            }
        }
    }
    for table in ["clipboard_history", "favorites", "deleted_history"] {
        if table == "deleted_history" && excluded_by.is_none() {
            continue;
        }
        let condition = if excluded_by.is_some() && table != "deleted_history" {
            format!("WHERE id NOT IN (SELECT id FROM exported.{table})")
        } else {
            String::new()
        };
        let external = if table != "favorites" {
            "is_external"
        } else {
            "0"
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT content_type,content,html_content,{external} FROM main.{table} {condition}"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let is_media = matches!(kind.as_str(), "image" | "file" | "video" | "audio")
                || row.get::<_, bool>(3)?;
            let content = if is_media {
                row.get::<_, String>(1)?
            } else {
                String::new()
            };
            let html: Option<String> = row.get(2)?;
            for path in SqliteClipboardRepository::attachment_paths(
                &content,
                html.as_deref(),
                is_media,
                |path| {
                    path.starts_with(&attachments)
                        || (excluded_by.is_some()
                            && path.ancestors().any(|a| {
                                a.file_name()
                                    .is_some_and(|v| v.eq_ignore_ascii_case("attachments"))
                            }))
                },
            )
            .map_err(|_| failure("backup_protected_media"))?
            {
                files.insert(attachment_name(&path, &attachments).ok_or_else(|| failure("backup_invalid"))?);
            }
            if table == "favorites" && is_media {
                let content = if excluded_by.is_some() {
                    encryption::decrypt_stored_value(&content)
                        .map_err(|_| failure("backup_protected_media"))?
                } else {
                    content
                };
                for name in content.lines() {
                    if !super::safe_relative(name) {
                        return Err(failure("backup_invalid"));
                    }
                    files.insert(Path::new("favorites").join(name));
                }
            }
        }
    }
    Ok(files)
}

pub(super) fn merge_local(stage: &Path, active: &Path) -> Result<()> {
    let local = read(&active.join(DB))?;
    let mut restored =
        Connection::open_with_flags(stage.join(DB), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    restored.busy_timeout(crate::database::DB_BUSY_TIMEOUT)?;
    verify(&restored)?;
    if schema(&restored)? != super::SCHEMA_VERSION {
        return Err(failure("backup_schema"));
    }
    for path in media(&restored, Path::new(ARCHIVE_ROOT), None)? {
        let path = stage.join(path);
        if !path.canonicalize()?.starts_with(stage.canonicalize()?) {
            return Err(failure("backup_media"));
        }
    }
    let tx = restored.transaction()?;
    let mut stmt = local.prepare("SELECT key,value FROM settings")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        if internal(&key) && key != WAKE_HOTKEY_MIGRATED {
            // 原样保留本机设置，损坏的暂停状态由启动时的暂停逻辑处理。
            let value = rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(1)?);
            tx.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
                (key, value),
            )?;
        }
    }
    crate::database::seed_defaults(&tx)?;
    tx.commit()?;
    drop(restored);
    rewrite(&stage.join(DB), Path::new(ARCHIVE_ROOT), active)
}
