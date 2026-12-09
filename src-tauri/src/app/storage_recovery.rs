use std::{error::Error, fmt, fs, path::Path};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};

#[derive(Debug)]
pub(crate) struct StorageError(Box<dyn Error>);
impl From<Box<dyn Error>> for StorageError {
    fn from(value: Box<dyn Error>) -> Self {
        Self(value)
    }
}
impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl Error for StorageError {}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Messages {
    unavailable: String,
    retry: String,
    choose: String,
    use_default: String,
    restore_failed: String,
    restored: String,
}

fn messages() -> Messages {
    #[cfg(target_os = "macos")]
    let chinese = objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .is_some_and(|lang| lang.to_string().to_lowercase().starts_with("zh"));
    #[cfg(not(target_os = "macos"))]
    let chinese = false;
    let mut all: std::collections::HashMap<String, Messages> =
        serde_json::from_str(include_str!("../../../src/startupStorageMessages.json"))
            .expect("startup localization");
    all.remove(if chinese { "zh" } else { "en" }).unwrap()
}

fn portable_redirect(default: &Path, portable: &Path) -> std::path::PathBuf {
    let hash = crate::database::stable_bytes_hash(portable.as_os_str().as_encoded_bytes());
    default.join(format!(".dewclip-portable-recovery-{hash:x}"))
}

pub(super) fn portable_location(
    default: &Path,
    portable: &Path,
) -> std::io::Result<std::path::PathBuf> {
    match fs::read_to_string(portable_redirect(default, portable)) {
        Ok(value) => {
            let chosen = std::path::PathBuf::from(value);
            if chosen.is_absolute() && chosen.is_dir() {
                Ok(chosen)
            } else {
                Err(std::io::ErrorKind::NotFound.into())
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(portable.into()),
        Err(e) => Err(e),
    }
}

fn select(
    default: &Path,
    portable: Option<&Path>,
    target: Option<&Path>,
) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(default)?;
    let mut value = String::new();
    if let Some(target) = target {
        let target = target.canonicalize()?;
        if !target.is_dir()
            || target
                .ancestors()
                .any(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        {
            return Err("storage_unavailable".into());
        }
        let database = target.join("clipboard.db");
        if database.exists() {
            if !database.symlink_metadata()?.is_file() {
                return Err("storage_unavailable".into());
            }
            let conn = rusqlite::Connection::open_with_flags(
                database,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            let version =
                conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                    r.get::<_, i64>(0)
                })?;
            if !(1..=super::backup::SCHEMA_VERSION).contains(&version) {
                return Err("storage_unavailable".into());
            }
            conn.prepare("SELECT id FROM clipboard_history")?;
        } else {
            for item in fs::read_dir(&target)? {
                let item = item?;
                if item.file_name() != ".DS_Store" || !item.file_type()?.is_file() {
                    return Err("storage_unavailable".into());
                }
            }
        }
        if target != default.canonicalize()? {
            value = target.to_str().ok_or("storage_unavailable")?.to_owned();
        }
    }
    if let Some(portable) = portable {
        let destination = target.unwrap_or(default).canonicalize()?;
        super::data_directory::atomic_write(
            &portable_redirect(default, portable),
            destination
                .to_str()
                .ok_or("storage_unavailable")?
                .as_bytes(),
        )?;
    } else {
        super::data_directory::atomic_write(&default.join("datapath.txt"), value.as_bytes())?;
    }
    Ok(())
}

pub(super) fn restore_finished(app: &AppHandle, safety: &Path) {
    app.dialog()
        .message(
            messages()
                .restored
                .replace("{path}", &safety.to_string_lossy()),
        )
        .title("DewClip")
        .show(|_| {});
}

pub(super) fn restore_failed(app: &AppHandle) {
    app.dialog()
        .message(messages().restore_failed)
        .title("DewClip")
        .show(|_| {});
}

pub(crate) fn choose(app: AppHandle) {
    let m = messages();
    app.dialog()
        .message(m.unavailable)
        .title("DewClip")
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            m.retry.clone(),
            m.choose.clone(),
            m.use_default.clone(),
        ))
        .show_with_result(move |answer| {
            let restart = |app: &AppHandle| {
                if super::commands::relaunch(app.clone()).is_err() {
                    choose(app.clone());
                }
            };
            let MessageDialogResult::Custom(label) = answer else {
                std::process::exit(1)
            };
            if label == m.retry {
                restart(&app);
                return;
            }
            let Ok(default) = super::setup::default_app_data_dir(app.path()) else {
                choose(app);
                return;
            };
            let portable = super::setup::portable_data_dir();
            if label == m.choose {
                app.dialog().file().pick_folder(move |path| {
                    if let Some(path) = path.and_then(|p| p.into_path().ok()) {
                        if select(&default, portable.as_deref(), Some(&path)).is_ok() {
                            restart(&app);
                            return;
                        }
                    }
                    choose(app);
                });
            } else if label == m.use_default && select(&default, portable.as_deref(), None).is_ok()
            {
                restart(&app);
            } else {
                choose(app);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selecting_default_keeps_the_custom_folder_and_selecting_an_unrelated_folder_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let default = tmp.path().join("default");
        let other = tmp.path().join("custom");
        fs::create_dir(&default).unwrap();
        fs::create_dir(&other).unwrap();
        select(&default, None, Some(&other)).unwrap();
        fs::write(other.join("personal"), b"keep").unwrap();
        select(&default, None, None).unwrap();
        assert_eq!(
            super::super::data_directory::startup_directory(&default).unwrap(),
            default
        );
        assert!(select(&default, None, Some(&other)).is_err());
        assert_eq!(fs::read(other.join("personal")).unwrap(), b"keep");
        select(&default, Some(&other), None).unwrap();
        assert_eq!(
            portable_location(&default, &other).unwrap(),
            default.canonicalize().unwrap()
        );
        assert_eq!(fs::read(other.join("personal")).unwrap(), b"keep");
    }
}
