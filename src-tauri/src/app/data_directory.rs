//! Session storage and user-requested moves of the active data directory.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};

const MOVE_REQUEST: &str = ".dewclip-data-directory-move.json";
const OWNER: &str = ".dewclip-data-directory";
pub(crate) const SESSION_OWNER: &str = ".dewclip-session";
const OWNER_NAME: &str = "DewClip\n";

pub(crate) fn owns_session(path: &Path) -> bool {
    let marker = path.join(SESSION_OWNER);
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && marker.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && std::fs::read_to_string(marker).is_ok_and(|value| value == OWNER_NAME)
}

pub(crate) fn session_storage_root(data_dir: &Path) -> PathBuf {
    let root = data_dir.join("session");
    // An unmarked session directory can belong to the user. Leave it in place.
    for number in 0.. {
        let path = if number == 0 {
            root.clone()
        } else {
            data_dir.join(format!("session.{number}"))
        };
        if owns_session(&path) {
            return path;
        }
        if path.symlink_metadata().is_err() {
            return path;
        }
    }
    unreachable!()
}

pub(crate) fn prepare_session(data_dir: &Path) -> std::io::Result<()> {
    let root = session_storage_root(data_dir);
    if owns_session(&root) {
        return Ok(());
    }
    std::fs::create_dir(&root)?;
    std::fs::write(root.join(SESSION_OWNER), OWNER_NAME)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RequestedMove {
    source: PathBuf,
    destination: PathBuf,
    id: uuid::Uuid,
}

fn error(context: &str, err: impl std::fmt::Display) -> String {
    crate::error!("Data directory ({context}): {err}");
    format!("data_directory_failed: {err}")
}

pub(crate) fn localized_directory_error(error: &str, chinese: bool) -> String {
    let (code, detail) = error.split_once(": ").unwrap_or((error, ""));
    if !code.starts_with("data_directory_") { return error.into(); }
    let messages: serde_json::Value = serde_json::from_str(
        include_str!("../../../src/shared/dataDirectoryMessages.json")
    ).expect("valid data directory translations");
    let Some(message) = messages[if chinese { "zh" } else { "en" }][code].as_str() else {
        return error.into();
    };
    if detail.is_empty() { message.into() } else { format!("{message}\n{detail}") }
}

fn validate_move_target(source: &Path, target: &Path) -> Result<PathBuf, String> {
    let source = source.canonicalize().map_err(|e| error("检查原目录", e))?;
    let target = target
        .canonicalize()
        .map_err(|e| error("检查目标目录", e))?;
    if source == target {
        return Ok(target);
    }
    if target.starts_with(&source)
        || source.starts_with(&target)
        || target.ancestors().any(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
    {
        return Err("data_directory_nested".into());
    }
    for entry in std::fs::read_dir(&target).map_err(|e| error("检查目标目录", e))? {
        let entry = entry.map_err(|e| error("检查目标目录", e))?;
        if entry.file_name() == ".DS_Store" && entry.file_type().map_err(|e| error("Finder", e))?.is_file() {
            continue;
        }
        if entry.file_name() != OWNER
            || !entry
                .file_type()
                .map_err(|e| error("检查目录标记", e))?
                .is_file()
            || std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|value| uuid::Uuid::parse_str(value.strip_prefix(OWNER_NAME)?).ok())
                .is_none()
        {
            return Err("data_directory_not_empty".into());
        }
    }
    Ok(target)
}

pub(super) fn atomic_write(path: &Path, value: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(value)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// The next process makes the final copy, after the old process releases both
/// the database and its attachment writers.
pub(crate) fn request_move(config: &Path, source: &Path, target: &Path) -> Result<(), String> {
    let target = validate_move_target(source, target)?;
    let source = source.canonicalize().map_err(|e| error("检查原目录", e))?;
    let request_path = config.join(MOVE_REQUEST);
    if source == target {
        return match std::fs::remove_file(request_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(error("取消目录迁移", e)),
        };
    }
    let request = RequestedMove {
        source,
        destination: target,
        id: uuid::Uuid::new_v4(),
    };
    let bytes = serde_json::to_vec(&request).map_err(|e| error("生成迁移请求", e))?;
    atomic_write(&request_path, &bytes).map_err(|e| error("保存迁移请求", e))
}

pub(crate) fn apply_requested_move(
    config: &Path,
    source: &Path,
) -> Result<Option<PathBuf>, String> {
    let path = config.join(MOVE_REQUEST);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error("读取迁移请求", e)),
    };
    let request: RequestedMove =
        serde_json::from_slice(&bytes).map_err(|e| error("读取迁移请求", e))?;
    let current = source.canonicalize().map_err(|e| error("检查原目录", e))?;
    if current == request.destination {
        let _ = std::fs::remove_file(path);
        return Ok(None);
    }
    if current != request.source {
        return Err("data_directory_changed".into());
    }
    publish_move(config, source, &request)?;
    // The redirect is the commit point. A stale request is harmless next time.
    let _ = std::fs::remove_file(path);
    Ok(Some(request.destination))
}

fn publish_move(config: &Path, source: &Path, request: &RequestedMove) -> Result<(), String> {
    let target = &request.destination;
    let id = request.id.to_string();
    let stage = target.with_file_name(format!(".dewclip-move-{id}"));
    let marker = target.join(OWNER);
    let marker_value = format!("{OWNER_NAME}{id}");
    let published = target.canonicalize().is_ok_and(|path| path == *target)
        && marker.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && std::fs::read_to_string(&marker).is_ok_and(|value| value == marker_value);
    let old_marker = if published {
        None
    } else {
        if validate_move_target(source, target)? != *target {
            return Err("data_directory_changed".into());
        }
        match std::fs::read(&marker) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(error("读取目录标记", e)),
        }
    };
    let old_permissions = std::fs::metadata(target)
        .map_err(|e| error("检查目标目录", e))?
        .permissions();
    if !published {
        if stage.exists() {
            // The random name is recorded before staging, so an interrupted copy
            // can discard this specific staging directory and start over.
            std::fs::remove_dir_all(&stage).map_err(|e| error("清理上次暂存目录", e))?;
        }
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&stage)
            .map_err(|e| error("创建暂存目录", e))?;
        let result = (|| {
            copy_data_snapshot(source, target, &stage)?;
            std::fs::write(stage.join(OWNER), &marker_value).map_err(|e| error("标记数据目录", e))?;
            if validate_move_target(source, target)? != *target {
                return Err("data_directory_changed".into());
            }
            // Keep Finder metadata when replacing the validated destination.
            if old_marker.is_some() {
                std::fs::remove_file(&marker).map_err(|e| error("更新目录标记", e))?;
            }
            let finder = target.join(".DS_Store");
            let moved_finder = match std::fs::rename(&finder, stage.join(".DS_Store")) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => {
                    if let Some(bytes) = &old_marker {
                        std::fs::write(&marker, bytes).map_err(|e| error("恢复目录标记", e))?;
                    }
                    return Err(error("Finder", e));
                }
            };
            if let Err(e) = std::fs::rename(&stage, target) {
                if moved_finder {
                    std::fs::rename(stage.join(".DS_Store"), &finder).map_err(|e| error("Finder", e))?;
                }
                if let Some(bytes) = &old_marker {
                    std::fs::write(&marker, bytes).map_err(|e| error("恢复目录标记", e))?;
                }
                return Err(error("提交暂存目录", e));
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
            return result;
        }
    }
    let result = (|| {
        check_database(&target.join("clipboard.db"))?;
        atomic_write(
            &config.join("datapath.txt"),
            target.to_string_lossy().as_bytes(),
        )
        .map_err(|e| error("提交数据目录配置", e))
    })();
    if result.is_err() {
        // Restore an empty destination while keeping the original database in use.
        std::fs::rename(target, &stage).map_err(|e| error("撤销目录切换", e))?;
        std::fs::create_dir(target).map_err(|e| error("恢复目标空目录", e))?;
        if stage.join(".DS_Store").is_file() {
            std::fs::rename(stage.join(".DS_Store"), target.join(".DS_Store")).map_err(|e| error("Finder", e))?;
        }
        std::fs::set_permissions(target, old_permissions)
            .map_err(|e| error("恢复目标目录权限", e))?;
        if let Some(bytes) = &old_marker {
            std::fs::write(&marker, bytes).map_err(|e| error("恢复目录标记", e))?;
        }
        std::fs::remove_dir_all(&stage).map_err(|e| error("清理暂存目录", e))?;
    }
    result
}

fn copy_data_snapshot(source: &Path, target: &Path, stage: &Path) -> Result<(), String> {
    let db_path = stage.join("clipboard.db");
    let database = Connection::open_with_flags(
        source.join("clipboard.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| error("打开原数据库", e))?;
    database.busy_timeout(crate::database::DB_BUSY_TIMEOUT).map_err(|e| error("打开原数据库", e))?;
    database
        .backup(rusqlite::DatabaseName::Main, &db_path, None)
        .map_err(|e| error("复制数据库快照", e))?;
    for folder in ["attachments", "favorites"] {
        copy_owned_path(&source.join(folder), &stage.join(folder))
            .map_err(|e| error("复制附件", e))?;
    }
    let background: Option<String> = database
        .query_row(
            "SELECT value FROM settings WHERE key = 'app.custom_background'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| error("读取背景路径", e))?;
    if let Some(relative) = background
        .as_deref()
        .and_then(|path| Path::new(path).strip_prefix(source).ok())
    {
        if !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err("data_directory_invalid_background".into());
        }
        if !stage.join(relative).exists() {
            copy_owned_path(&source.join(relative), &stage.join(relative))
                .map_err(|e| error("复制背景图片", e))?;
        }
    }
    drop(database);
    rewrite_database(
        &db_path,
        source,
        target,
        &crate::infrastructure::encryption::decrypt_stored_value,
        &|value| {
            crate::infrastructure::encryption::encrypt_value(value)
                .ok_or_else(|| "path encryption unavailable".into())
        },
    )?;
    for name in ["master.key", "master.key.dpapi"] {
        copy_owned_path(&source.join(name), &stage.join(name))
            .map_err(|e| error("复制加密密钥", e))?;
    }
    check_database(&db_path)
}

fn copy_owned_path(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if metadata.is_dir() {
        std::fs::create_dir_all(destination)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_owned_path(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else if metadata.is_file() {
        std::fs::create_dir_all(destination.parent().expect("snapshot path has a parent"))?;
        std::fs::copy(source, destination)?;
        std::fs::File::open(destination)?.sync_all()?;
    } else {
        return Err(std::io::Error::other(
            "unsupported file in application data directory",
        ));
    }
    Ok(())
}

fn check_database(path: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| error("读取原数据库", e))?;
    conn.busy_timeout(crate::database::DB_BUSY_TIMEOUT).map_err(|e| error("读取原数据库", e))?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|e| error("检查数据库", e))?;
    if check != "ok" {
        return Err(error("检查数据库", check));
    }
    Ok(())
}

pub(crate) fn startup_directory(default: &Path) -> Result<PathBuf, String> {
    let active = redirected_directory(default)?;
    std::fs::create_dir_all(&active).map_err(|e| error("创建数据目录", e))?;
    Ok(active)
}

fn redirected_directory(default: &Path) -> Result<PathBuf, String> {
    let redirect = default.join("datapath.txt");
    let value = match std::fs::read_to_string(&redirect) {
        Ok(value) => value,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(default.into()),
        Err(e) => return Err(error("读取自定义目录", e)),
    };
    let path = PathBuf::from(value.trim());
    if value.trim().is_empty() {
        return Ok(default.into());
    }
    if !path.is_dir() || value.trim().to_ascii_lowercase().ends_with(".app") {
        return Err("data_directory_unavailable".into());
    }
    Ok(path)
}

// 同一个地址可以混用原文和百分号编码，按旧路径的 UTF-8 字节逐个匹配。
fn after_url_path<'a>(address: &'a str, path: &str) -> Option<&'a str> {
    let mut offset = 0;
    for byte in path.bytes() {
        let raw = *address.as_bytes().get(offset)?;
        if raw == b'%' && address.get(offset + 1..offset + 3)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok()) == Some(byte)
        {
            offset += 3;
        } else if raw == byte {
            offset += 1;
        } else {
            return None;
        }
    }
    address.get(offset..)
}

fn directory_end(suffix: &str) -> bool {
    suffix.starts_with('/') || suffix.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("%2F"))
}

pub(super) fn rewrite_text(
    value: &str,
    source: &Path,
    destination: &Path,
    boundary: impl Fn(&str) -> bool,
) -> String {
    let old = source.to_string_lossy();
    let new = destination.to_string_lossy();
    let encoded = |s: &str| {
        s.split('/')
            .map(|part| urlencoding::encode(part).into_owned())
            .collect::<Vec<_>>()
            .join("/")
    };
    let paths = [
        (old.to_string(), new.to_string()),
        (encoded(&old), encoded(&new)),
        (urlencoding::encode(&old).into_owned(), urlencoding::encode(&new).into_owned()),
    ];
    let plain = |text: &str| {
        let mut result = text.to_owned();
        for (from, to) in &paths {
            if result == *from {
                return to.clone();
            }
            let ranges: Vec<_> = result.rmatch_indices(from).filter_map(|(start, matched)| {
                let end = start + matched.len();
                boundary(&result[end..]).then_some(start..end)
            }).collect();
            for range in ranges {
                result.replace_range(range, to);
            }
        }
        result
    };

    let Some((before, urls)) = value.split_once("file://") else { return plain(value) };
    let new = crate::services::clipboard::local_image_url(destination);
    let mut result = plain(before);
    for address in urls.split("file://") {
        let suffix = address.strip_prefix(old.as_ref()).filter(|s| boundary(s))
            .or_else(|| after_url_path(address, &old).filter(|s| boundary(s)));
        let rest = if let Some(suffix) = suffix {
            result.push_str(&new);
            suffix
        } else {
            result.push_str("file://");
            address
        };
        // 地址之外还可能有普通路径，例如同一条富文本里的备用图片。
        let end = rest.find(['"', '\'', '>', '\n']).unwrap_or(rest.len());
        result.push_str(&rest[..end]);
        result.push_str(&plain(&rest[end..]));
    }
    result
}

fn rewrite_value<D, E>(
    value: &str,
    has_envelope: bool,
    rewrite: impl FnOnce(&str) -> String,
    decrypt: &D,
    encrypt: &E,
) -> Result<String, String>
where
    D: Fn(&str) -> Result<String, String>,
    E: Fn(&str) -> Result<String, String>,
{
    if has_envelope && crate::infrastructure::encryption::is_encrypted_value(value) {
        let plain = decrypt(value).map_err(|e| error("解密路径", e))?;
        let rewritten = rewrite(&plain);
        if plain == rewritten {
            return Ok(value.into());
        }
        return encrypt(&rewritten).map_err(|e| error("加密路径", e));
    }
    Ok(rewrite(value))
}

pub(super) fn rewrite_database<D, E>(
    path: &Path,
    source: &Path,
    destination: &Path,
    decrypt: &D,
    encrypt: &E,
) -> Result<(), String>
where
    D: Fn(&str) -> Result<String, String>,
    E: Fn(&str) -> Result<String, String>,
{
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| error("打开数据库", e))?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|e| error("锁定数据库", e))?;
    let transaction = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| error("开始路径迁移", e))?;
    let media_path = |value: &str| {
        ["attachments", "favorites"].iter().fold(value.to_owned(), |value, folder| {
            rewrite_text(&value, &source.join(folder), &destination.join(folder), directory_end)
        })
    };
    for table in ["clipboard_history", "deleted_history", "favorites"] {
        let mut statement = transaction
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|e| error("检查数据字段", e))?;
        let columns = statement
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| error("检查数据字段", e))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| error("读取数据字段", e))?;
        drop(statement);
        if columns.is_empty() {
            continue;
        }
        for column in ["content", "html_content"] {
            if !columns.iter().any(|v| v == column) {
                continue;
            }
            let condition = if column == "content" {
                if columns.iter().any(|v| v == "is_external") {
                    "(is_external = 1 OR content_type IN ('image','video','file','audio'))"
                } else {
                    "content_type IN ('image','video','file','audio')"
                }
            } else {
                "1 = 1"
            };
            let has_envelope = if table == "favorites" && columns.iter().any(|v| v == "is_encrypted") {
                "is_encrypted"
            } else {
                "1"
            };
            let mut statement = transaction
                .prepare(&format!(
                    "SELECT id, {column}, {has_envelope} FROM {table} WHERE {column} IS NOT NULL AND {condition}"
                ))
                .map_err(|e| error("读取媒体路径", e))?;
            let rows = statement
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)))
                .map_err(|e| error("读取媒体路径", e))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| error("读取媒体路径", e))?;
            drop(statement);
            for (id, value, has_envelope) in rows {
                let updated = rewrite_value(&value, has_envelope, media_path, decrypt, encrypt)?;
                if updated != value {
                    transaction
                        .execute(
                            &format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"),
                            rusqlite::params![updated, id],
                        )
                        .map_err(|e| error("更新媒体路径", e))?;
                }
            }
        }
    }
    let has_queue: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pending_attachment_deletions')",
        [], |row| row.get(0),
    ).map_err(|e| error("检查待清理附件", e))?;
    if has_queue {
        let mut stmt = transaction.prepare("SELECT path FROM pending_attachment_deletions")
            .map_err(|e| error("读取待清理附件", e))?;
        let paths = stmt.query_map([], |row| row.get::<_, String>(0))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| error("读取待清理附件", e))?;
        for path in paths {
            let updated = media_path(&path);
            if updated != path {
                transaction.execute("UPDATE pending_attachment_deletions SET path = ?1 WHERE path = ?2", [&updated, &path])
                    .map_err(|e| error("更新待清理附件", e))?;
            }
        }
    }
    let settings_exist: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| error("检查设置", e))?;
    if settings_exist {
        let value: Option<String> = transaction
            .query_row(
                "SELECT value FROM settings WHERE key='app.custom_background'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| error("读取背景路径", e))?;
        if let Some(value) = value {
            let updated = rewrite_value(&value, true, |value| {
                rewrite_text(value, source, destination, directory_end)
            }, decrypt, encrypt)?;
            if updated != value {
                transaction
                    .execute(
                        "UPDATE settings SET value=?1 WHERE key='app.custom_background'",
                        [updated],
                    )
                    .map_err(|e| error("更新背景路径", e))?;
            }
        }
    }
    transaction.commit().map_err(|e| error("提交路径迁移", e))
}

#[cfg(test)]
mod tests;
