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
use std::{fs, io};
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

fn rewrite(database: &Path, source: &Path, target: &Path) -> Result<()> {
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

pub(super) fn export_media(
    database: &Path,
    root: &Path,
    is_file: impl Fn(&Path) -> bool,
) -> Result<BTreeSet<PathBuf>> {
    let mut conn = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = conn.transaction()?;
    let mut files = media(&tx, Some(root), &is_file)?;
    tx.commit()?;
    // 目录名里的 ? 和 # 会影响缺失图片的地址解析。改写后再按恢复规则核对一次。
    rewrite(database, root, Path::new(ARCHIVE_ROOT))?;
    files.extend(media(&conn, None, &is_file)?);
    Ok(files)
}

pub(super) fn restored_media(conn: &Connection, stage: &Path) -> Result<BTreeSet<PathBuf>> {
    media(conn, None, &|name| stage.join(name).is_file())
}

// 同名的外部文件可能已经被编辑。只有原路径确实不存在或两份内容相同时才可改写。
fn can_relocate_attachment(original: &Path, current: &Path) -> io::Result<bool> {
    let metadata = match original.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Ok(link) if link.is_symlink() => original.metadata()?,
        result => result?,
    };
    if !metadata.is_file() || metadata.len() != current.metadata()?.len() {
        return Ok(false);
    }
    Ok(fs::read(original)? == fs::read(current)?)
}

fn repair_attachment_path(content: Option<&mut String>, html: Option<&mut String>, old: &Path, current: &Path) {
    if let Some(paths) = content {
        let target = current.to_string_lossy();
        // 单张图片的访达原名可以含换行。文件列表只改完整的一行，避免误改同名前缀的其他文件。
        if Path::new(paths.as_str()) == old {
            *paths = target.into_owned();
        } else {
            *paths = paths.split('\n').map(|line| {
                if Path::new(line.trim()) == old { target.as_ref() } else { line }
            }).collect::<Vec<_>>().join("\n");
        }
    }
    if let Some(html) = html {
        for (from, to) in super::super::data_directory::path_replacements(old, current) {
            // 同一篇富文本里也可能有同名前缀的图片。只替换完整路径，保留网址参数和图片标记。
            let ranges: Vec<_> = html.rmatch_indices(&from).filter_map(|(start, text)| {
                let end = start + text.len();
                let suffix = html[end..].trim_start();
                (suffix.starts_with(['"', '\'', '?', '#', '>']) || suffix.starts_with("-->"))
                    .then_some(start..end)
            }).collect();
            for range in ranges {
                html.replace_range(range, &to);
            }
        }
    }
}

fn media(
    conn: &Connection,
    export_root: Option<&Path>,
    is_file: &impl Fn(&Path) -> bool,
) -> Result<BTreeSet<PathBuf>> {
    let root = export_root.unwrap_or_else(|| Path::new(ARCHIVE_ROOT));
    let attachments = root.join("attachments");
    let favorites = root.join("favorites");
    let in_backup = |path: &Path| {
        path.strip_prefix(root).is_ok_and(|name| {
            name.to_str().is_some_and(super::safe_relative) && is_file(name)
        })
    };
    let image_exists = |path: &Path| {
        if path.starts_with(&attachments) || path.starts_with(&favorites) {
            return in_backup(path);
        }
        let Some(dir) = export_root else { return false };
        if !path.iter().any(|part| part == "attachments") {
            return false;
        }
        // 外部文件名也可能含 # 或 ?。无法确认它缺失时，不能截短后去匹配另一张图。
        if !matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return true;
        }
        crate::database::resolve_current_attachment(path, dir)
            .is_some_and(|current| in_backup(&current))
    };
    let mut files = BTreeSet::new();
    for table in ["clipboard_history", "favorites"] {
        let external = if table == "favorites" { "0" } else { "is_external" };
        let mut stmt = conn.prepare(&format!(
            "SELECT id,CASE WHEN {external} OR content_type IN ('image','file','video','audio')
                            THEN content END,html_content FROM {table}"
        ))?;
        let mut rows = stmt.query([])?;
        let mut repairs = Vec::new();
        while let Some(row) = rows.next()? {
            let mut content: Option<String> = row.get(1)?;
            let mut html: Option<String> = row.get(2)?;
            if content.is_none() && html.is_none() {
                continue;
            }
            if table == "favorites" {
                if let Some(names) = &content {
                    for name in names.lines() {
                        if !super::safe_relative(name) {
                            return Err(failure("backup_invalid"));
                        }
                        files.insert(Path::new("favorites").join(name));
                    }
                }
            }
            let paths = SqliteClipboardRepository::plain_attachment_paths(
                content.as_deref().unwrap_or_default(),
                html.as_deref(),
                content.is_some(),
                Path::is_absolute,
                image_exists,
            ).map_err(|_| failure("backup_media"))?;
            let mut changed = false;
            for path in paths {
                let current = if path.starts_with(&attachments) {
                    path
                } else if path.starts_with(&favorites) {
                    // 直接引用常用文件的历史可能比常用内容保留更久。
                    if !in_backup(&path) {
                        continue;
                    }
                    path
                } else {
                    // 迁移后旧目录可能仍在，备份只收当前目录里的副本。
                    let Some(data_dir) = export_root else { continue };
                    let Some(found) = crate::database::resolve_current_attachment(&path, data_dir) else {
                        continue;
                    };
                    if !matches!(can_relocate_attachment(&path, &found), Ok(true)) {
                        continue;
                    }
                    repair_attachment_path(content.as_mut(), html.as_mut(), &path, &found);
                    changed = true;
                    found
                };
                let name = current.strip_prefix(root)?;
                if name == Path::new("attachments") || !name.to_str().is_some_and(super::safe_relative) {
                    return Err(failure("backup_invalid"));
                }
                files.insert(name.to_owned());
            }
            if changed {
                repairs.push((row.get::<_, i64>(0)?, content, html));
            }
        }
        if !repairs.is_empty() {
            let mut update = conn.prepare(&format!(
                "UPDATE {table} SET content=coalesce(?2,content),html_content=?3 WHERE id=?1"
            ))?;
            for repair in repairs {
                update.execute(repair)?;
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
    for path in restored_media(&restored, stage)? {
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
