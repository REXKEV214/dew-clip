use super::{database, failure, safe_relative, Manifest, Result, ARCHIVE_ROOT, DB};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile, TempDir};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

fn private_dir(prefix: &str, parent: &Path) -> io::Result<TempDir> {
    let mut builder = Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

fn inventory(root: &Path, name: &Path, paths: &mut Vec<(PathBuf, fs::Metadata)>) -> Result<()> {
    let path = root.join(name);
    let metadata = fs::symlink_metadata(&path)?;
    if !name.to_str().is_some_and(safe_relative) || !(metadata.is_file() || metadata.is_dir()) {
        return Err(failure("backup_media"));
    }
    let directory = metadata.is_dir();
    paths.push((name.to_owned(), metadata));
    if directory {
        for child in fs::read_dir(path)? {
            inventory(root, &name.join(child?.file_name()), paths)?;
        }
    }
    Ok(())
}

// Pin a WAL read snapshot at the same revision as the media inventory.
// No writer has to wait for SQLite backup or ZIP compression.
fn snapshot(root: &Path, copy: &Path) -> Result<Vec<(PathBuf, fs::Metadata)>> {
    let path = root.join(DB);
    let observer = database::read(&path)?;
    let revision = || observer.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0));
    for _ in 0..3 {
        let media_guard = crate::database::ATTACHMENT_WRITERS.write().unwrap();
        let before = revision()?;
        let mut paths = Vec::new();
        for folder in ["attachments", "favorites"] {
            match fs::symlink_metadata(root.join(folder)) {
                Ok(_) => inventory(root, Path::new(folder), &mut paths)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let reader = database::read(&path)?;
        reader.execute_batch("BEGIN")?;
        database::schema(&reader)?;
        if crate::database::media_writes_pending(root) || before != revision()? {
            continue;
        }
        drop(media_guard);
        reader.backup(rusqlite::DatabaseName::Main, copy, None)?;
        return Ok(paths);
    }
    Err(failure("backup_busy"))
}

fn add_media(
    zip: &mut ZipWriter<&mut File>,
    root: &Path,
    name: &Path,
    expected: &fs::Metadata,
) -> Result<()> {
    let name_str = name.to_str().ok_or_else(|| failure("backup_media"))?;
    if expected.is_dir() {
        zip.add_directory(name_str, SimpleFileOptions::default())?;
    } else {
        let path = root.join(name);
        if !path.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err(failure("backup_media"));
        }
        let mut input = File::open(path)?;
        let meta = input.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (meta.dev(), meta.ino()) != (expected.dev(), expected.ino()) {
                return Err(failure("backup_busy"));
            }
        }
        if meta.modified()? != expected.modified()? || meta.len() != expected.len() {
            return Err(failure("backup_busy"));
        }
        let options = SimpleFileOptions::default().large_file(meta.len() >= u32::MAX as u64);
        #[cfg(unix)]
        let options = {
            use std::os::unix::fs::PermissionsExt;
            options.unix_permissions(meta.permissions().mode() & 0o777)
        };
        zip.start_file(name_str, options)?;
        if io::copy(&mut input, zip)? != meta.len()
            || input.metadata()?.modified()? != meta.modified()?
        {
            return Err(failure("backup_busy"));
        }
    }
    Ok(())
}

// Resolve case variants and hard links to the same file on the source volume.
fn inventory_names(
    root: &Path,
    mut references: BTreeSet<PathBuf>,
    paths: &[(PathBuf, fs::Metadata)],
) -> Result<BTreeSet<PathBuf>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mut identities = HashSet::new();
        for name in &references {
            match fs::symlink_metadata(root.join(name)) {
                Ok(m) => {
                    identities.insert((m.dev(), m.ino()));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        for (name, m) in paths {
            if identities.contains(&(m.dev(), m.ino())) {
                references.insert(name.clone());
            }
        }
    }
    Ok(references)
}

fn owned_by(paths: &BTreeSet<PathBuf>, file: &Path) -> bool {
    file.ancestors().any(|ancestor| paths.contains(ancestor))
}

pub(super) fn export(root: &Path, target: &Path) -> Result<Manifest> {
    let parent = target
        .parent()
        .ok_or_else(|| failure("backup_export_failed"))?;
    let actual_parent = parent.canonicalize()?;
    let actual_root = root.canonicalize()?;
    if ["attachments", "favorites"]
        .iter()
        .any(|dir| actual_parent.starts_with(actual_root.join(dir)))
        || !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err(failure("backup_destination"));
    }
    let work = private_dir(".dewclip-snapshot-", &std::env::temp_dir())?;
    let raw_db = work.path().join("snapshot.db");
    let paths = snapshot(root, &raw_db)?;
    let db = work.path().join(DB);
    let skipped = database::portable_database(&raw_db, &db)?;
    let conn = database::read(&db)?;
    let public = database::media(&conn, root, None)?;
    if !public.iter().all(|name| root.join(name).exists()) {
        return Err(failure("backup_media"));
    }
    let public = inventory_names(root, public, &paths)?;
    // 在同一份快照中找出受保护的媒体和待删除的附件，包括这些文件的硬链接。
    let excluded = inventory_names(
        root,
        crate::infrastructure::encryption::read_with_key(|| {
            database::media(&database::read(&raw_db)?, root, Some(&db))
        })?,
        &paths,
    )?;
    let manifest = Manifest {
        app_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: database::schema(&conn)?,
        exported_at: chrono::Utc::now().to_rfc3339(),
        history: database::counts(&conn, "clipboard_history")?,
        favorites: database::counts(&conn, "favorites")?,
        skipped_encrypted: skipped,
    };
    drop(conn);
    database::rewrite(&db, root, Path::new(ARCHIVE_ROOT))?;
    let mut output = NamedTempFile::new_in(parent)?;
    let mut zip = ZipWriter::new(output.as_file_mut());
    zip.start_file("manifest.json", SimpleFileOptions::default())?;
    zip.write_all(&serde_json::to_vec(&manifest)?)?;
    zip.start_file(
        DB,
        SimpleFileOptions::default().large_file(fs::metadata(&db)?.len() >= u32::MAX as u64),
    )?;
    io::copy(&mut File::open(db)?, &mut zip)?;
    for (name, metadata) in paths {
        if !owned_by(&excluded, &name) || owned_by(&public, &name) {
            add_media(&mut zip, root, &name, &metadata)?;
        }
    }
    zip.finish()?.sync_all()?;
    output.persist(target)?;
    Ok(manifest)
}

fn name_allowed(name: &str, directory: bool) -> bool {
    let name = name.trim_end_matches('/');
    safe_relative(name)
        && (matches!(name, DB | "manifest.json") && !directory
            || matches!(name.split('/').next(), Some("attachments" | "favorites"))
                && (directory || name.contains('/')))
}

pub(super) fn prepare(root: &Path, source: &Path) -> Result<(TempDir, Manifest)> {
    let actual_root = root.canonicalize()?;
    let parent = actual_root
        .parent()
        .ok_or_else(|| failure("backup_invalid"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fs::metadata(parent)?.dev() != fs::metadata(&actual_root)?.dev() {
            return Err(failure("backup_mount_root"));
        }
    }
    let mut zip = ZipArchive::new(File::open(source)?)?;
    let mut manifest_file = zip.by_name("manifest.json")?;
    if manifest_file.size() > 1_048_576 {
        return Err(failure("backup_invalid"));
    }
    let manifest: Manifest = serde_json::from_reader((&mut manifest_file).take(1_048_577))?;
    drop(manifest_file);
    if !(1..=super::SCHEMA_VERSION).contains(&manifest.schema_version) {
        return Err(failure("backup_schema"));
    }

    let stage = private_dir(
        &format!(
            "DewClip-before-restore-{}-",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ),
        parent,
    )?;
    let space = crate::services::updater::free_space(stage.path())?;
    let mut total = 0u64;
    let mut names = HashSet::new();
    for n in 0..zip.len() {
        let file = zip.by_index(n)?;
        let kind = file.unix_mode().unwrap_or(0) & 0o170000;
        if !matches!(kind, 0 | 0o040000 | 0o100000)
            || !name_allowed(file.name(), file.is_dir())
            || file.enclosed_name().is_none()
            || !names.insert(file.name().trim_end_matches('/').to_owned())
        {
            return Err(failure("backup_invalid"));
        }
        total = total.saturating_add(file.size());
        if file.name() == DB {
            total = total.saturating_add(file.size());
        }
        if total > space {
            return Err(failure("backup_space"));
        }
    }
    let work = private_dir(".dewclip-verification-", parent)?;
    let snapshot = work.path().join(DB);
    for n in 0..zip.len() {
        let mut file = zip.by_index(n)?;
        if file.name() == "manifest.json" {
            continue;
        }
        let path = if file.name() == DB {
            snapshot.clone()
        } else {
            stage.path().join(file.name())
        };
        if file.is_dir() {
            fs::create_dir_all(path)?;
            continue;
        }
        fs::create_dir_all(path.parent().ok_or_else(|| failure("backup_invalid"))?)?;
        let mut out = File::create_new(path)?;
        let size = file.size();
        if io::copy(&mut (&mut file).take(size.saturating_add(1)), &mut out)? != size {
            return Err(failure("backup_invalid"));
        }
        #[cfg(unix)]
        if file.name() != DB {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = file.unix_mode() {
                out.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
            }
        }
        out.sync_all()?;
    }
    let conn = database::read(&snapshot)?;
    database::verify(&conn)?;
    if database::schema(&conn)? != manifest.schema_version {
        return Err(failure("backup_schema"));
    }
    drop(conn);
    if database::portable_database(&snapshot, &stage.path().join(DB))? != 0 {
        return Err(failure("backup_invalid"));
    }
    let prepared = database::read(&stage.path().join(DB))?;
    if database::counts(&prepared, "clipboard_history")? != manifest.history
        || database::counts(&prepared, "favorites")? != manifest.favorites
    {
        return Err(failure("backup_invalid"));
    }
    for name in database::media(&prepared, Path::new(ARCHIVE_ROOT), None)? {
        if !stage.path().join(name).exists() {
            return Err(failure("backup_media"));
        }
    }
    Ok((stage, manifest))
}
