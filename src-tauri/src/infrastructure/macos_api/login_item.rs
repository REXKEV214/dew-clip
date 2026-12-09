//! Launch at login through a user LaunchAgent. Without a Team ID, macOS binds
//! a bundled SMAppService agent to its binary's cdhash, which changes on update.
//! The bundled plist is kept solely to unregister DewClip 1.2.0 and earlier.

use crate::database::{AUTOSTART_FIRST_RUN_KEY, AUTOSTART_OFF_PENDING_KEY};
use crate::error::{AppError, AppResult};
use crate::infrastructure::app_path::app_bundle_for_executable;
use crate::infrastructure::repository::settings_repo::SqliteSettingsRepository;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSError, NSString, NSURL};
use rusqlite::Connection;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Cursor, Read, Write};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{OpenOptionsExt, PermissionsExt},
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BUNDLE_ID: &str = "io.github.rexkev214.dewclip";
const DEV_BUNDLE_ID: &str = "io.github.rexkev214.dewclip.dev";
const BUNDLED_LABEL: &str = "io.github.rexkev214.dewclip.autostart";
const BUNDLED_PLIST: &str = "io.github.rexkev214.dewclip.autostart.plist";
const MAX_PLIST_BYTES: usize = 64 * 1024;
pub(crate) const APPROVAL_REQUIRED: &str = "Launch at login is turned off in System Settings";

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ServiceStatus {
    NotRegistered,
    Enabled,
    RequiresApproval,
    Unverifiable,
}

impl ServiceStatus {
    fn from_system(value: isize) -> Self {
        match value {
            0 => Self::NotRegistered,
            1 => Self::Enabled,
            2 => Self::RequiresApproval,
            _ => Self::Unverifiable,
        }
    }
}

fn service_class() -> Option<&'static AnyClass> {
    // SMAppService is only in macOS 13+.
    AnyClass::get(c"SMAppService")
}

trait LoginItemSystem {
    fn plain_status(&self, path: &Path) -> ServiceStatus;
    fn bundled_status(&self) -> ServiceStatus;
    fn unregister_bundled(&self) -> AppResult<()>;
    fn running_service_name(&self) -> Option<OsString>;
}

enum BundledAgent {
    NotApplicable,
    Unverifiable,
    Service(Retained<AnyObject>),
}

impl BundledAgent {
    fn find(exe: &Path, identity: LoginIdentity) -> Self {
        if identity == LoginIdentity::Development {
            return Self::NotApplicable;
        }
        let service = app_bundle_for_executable(exe)
            .filter(|app| {
                app.join("Contents/Library/LaunchAgents")
                    .join(BUNDLED_PLIST)
                    .is_file()
            })
            .and_then(|_| service_class())
            .and_then(|class| {
                let name = NSString::from_str(BUNDLED_PLIST);
                unsafe { msg_send![class, agentServiceWithPlistName: &*name] }
            });
        service.map_or(Self::Unverifiable, Self::Service)
    }
}

impl LoginItemSystem for BundledAgent {
    fn plain_status(&self, path: &Path) -> ServiceStatus {
        let Some(class) = service_class() else {
            return ServiceStatus::Unverifiable;
        };
        let path = NSString::from_str(&path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&path);
        ServiceStatus::from_system(unsafe { msg_send![class, statusForLegacyURL: &*url] })
    }

    fn bundled_status(&self) -> ServiceStatus {
        match self {
            Self::NotApplicable => ServiceStatus::NotRegistered,
            Self::Unverifiable => ServiceStatus::Unverifiable,
            Self::Service(service) => {
                ServiceStatus::from_system(unsafe { msg_send![service, status] })
            }
        }
    }

    fn unregister_bundled(&self) -> AppResult<()> {
        let Self::Service(service) = self else {
            return Err(unverifiable_cleanup());
        };
        let result: Result<(), Retained<NSError>> =
            unsafe { msg_send![service, unregisterAndReturnError: _] };
        result.map_err(|error| AppError::Internal(error.localizedDescription().to_string()))
    }

    fn running_service_name(&self) -> Option<OsString> {
        std::env::var_os("XPC_SERVICE_NAME")
    }
}

fn unverifiable_cleanup() -> AppError {
    AppError::Validation(
        "Login item changes are deferred because macOS could not verify the old registration. Reopen the installed DewClip from Applications to retry"
            .into(),
    )
}

#[derive(Debug, Eq, PartialEq)]
enum UnregisterAction {
    None,
    Defer,
    Unverifiable,
    Unregister,
}

fn unregister_action(status: ServiceStatus, service_name: Option<&OsStr>) -> UnregisterAction {
    if status == ServiceStatus::NotRegistered {
        UnregisterAction::None
    } else if status == ServiceStatus::Unverifiable {
        UnregisterAction::Unverifiable
    } else if service_name == Some(OsStr::new(BUNDLED_LABEL)) {
        // The bundled agent and the old plain plist shared this label.
        UnregisterAction::Defer
    } else {
        UnregisterAction::Unregister
    }
}

pub(crate) fn open_settings() {
    if let Some(class) = service_class() {
        let _: () = unsafe { msg_send![class, openSystemSettingsLoginItems] };
    }
}

fn is_portable() -> bool {
    cfg!(feature = "portable") || crate::app::setup::portable_data_dir().is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LoginIdentity {
    Development,
    Release,
}

pub(crate) struct LoginItemAccess {
    identity: LoginIdentity,
    db_path: PathBuf,
    connection: Mutex<Option<Connection>>,
}

impl LoginItemAccess {
    pub fn new(identifier: &str, db_path: PathBuf) -> Self {
        Self {
            identity: LoginIdentity::from_config(identifier, cfg!(debug_assertions)),
            db_path,
            connection: Mutex::new(None),
        }
    }

    /// The first worker reconciles before any settings read or toggle. Native
    /// ServiceManagement calls leave the shared history connection available.
    pub fn with_items<T>(
        &self, home: &Path, identifier: &str,
        operation: impl FnOnce(&mut Connection, &Path, LoginIdentity) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut slot = self.connection.lock().unwrap();
        let conn = match slot.as_mut() {
            Some(conn) => conn,
            None => {
                let mut conn = Connection::open_with_flags(&self.db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                conn.busy_timeout(crate::database::DB_BUSY_TIMEOUT)?;
                if let Err(error) = reconcile_on_start(&mut conn, home, identifier, self.identity) {
                    crate::error!("[autostart] Could not reconcile login items: {error}");
                }
                slot.insert(conn)
            }
        };
        operation(conn, home, self.identity)
    }
}

impl LoginIdentity {
    pub(crate) fn from_config(identifier: &str, debug: bool) -> Self {
        if debug || identifier.ends_with(".dev") {
            Self::Development
        } else {
            Self::Release
        }
    }

    fn bundle_id(self) -> &'static str {
        match self {
            Self::Development => DEV_BUNDLE_ID,
            Self::Release => BUNDLE_ID,
        }
    }
}

fn plain_agent_path(home: &Path, bundle_id: &str) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{bundle_id}.autostart.plist"))
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;")
}

fn plain_agent_plist(bundle_id: &str, exe: &str) -> String {
    let bundle_id = xml_escape(bundle_id);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{bundle_id}.login</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--minimized</string>
	</array>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>{bundle_id}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        xml_escape(exe)
    )
}

#[derive(Debug, Eq, PartialEq)]
struct AgentProgram {
    old_label: bool,
    path: PathBuf,
}

fn parse_program(dict: &plist::Dictionary, old_label: bool) -> Option<AgentProgram> {
    let path = PathBuf::from(
        dict.get("ProgramArguments")?
            .as_array()?
            .first()?
            .as_string()?,
    );
    (path.is_absolute() && !path.as_os_str().as_bytes().contains(&0))
        .then_some(AgentProgram { old_label, path })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProgramStatus {
    Missing,
    Executable,
    Unusable,
}

fn program_status(path: &Path) -> ProgramStatus {
    match fs::metadata(path) {
        Ok(file) if file.is_file() => {
            let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
                return ProgramStatus::Unusable;
            };
            if unsafe { libc::access(path.as_ptr(), libc::X_OK) } == 0 {
                ProgramStatus::Executable
            } else {
                ProgramStatus::Unusable
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => ProgramStatus::Missing,
        _ => ProgramStatus::Unusable,
    }
}

#[derive(Debug, Eq, PartialEq)]
enum PlainAgent {
    Missing,
    InvalidProgram(Vec<u8>),
    Unrecognized(&'static str),
    ReadFailed(&'static str),
    Known(AgentProgram, ProgramStatus, Vec<u8>),
}

impl PlainAgent {
    fn read(path: &Path, bundle_id: &str) -> Self {
        match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.is_file() => {
                return Self::Unrecognized("the path is not a regular file");
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::Missing,
            Err(_) => return Self::ReadFailed("the file type could not be verified"),
        }
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::Missing,
            Err(_) => return Self::ReadFailed("the file could not be opened"),
        };
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Self::ReadFailed("the opened file could not be verified as a regular file");
        }
        let mut contents = Vec::new();
        if file
            .take((MAX_PLIST_BYTES + 1) as u64)
            .read_to_end(&mut contents)
            .is_err()
        {
            return Self::ReadFailed("the plist could not be read");
        }
        if contents.len() > MAX_PLIST_BYTES {
            return Self::ReadFailed("the plist exceeds the size limit");
        }
        let Ok(plist) = plist::Value::from_reader(Cursor::new(&contents)) else {
            return Self::ReadFailed("the plist could not be read or parsed");
        };
        let Some(dict) = plist.as_dictionary() else {
            return Self::Unrecognized("the plist has no DewClip service label");
        };
        let label = dict.get("Label").and_then(plist::Value::as_string);
        let old_label = match label.and_then(|label| label.strip_prefix(bundle_id)) {
            Some(".autostart") => true,
            Some(".login") => false,
            _ => return Self::Unrecognized("the plist has no matching DewClip service label"),
        };
        match parse_program(dict, old_label) {
            Some(program) => {
                let status = program_status(&program.path);
                Self::Known(program, status, contents)
            }
            None => Self::InvalidProgram(contents),
        }
    }

    fn owned_contents(&self) -> Option<&[u8]> {
        match self {
            Self::Known(.., contents) | Self::InvalidProgram(contents) => Some(contents),
            _ => None,
        }
    }
}

fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn temporary_agent_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(".dewclip-{}.tmp", uuid::Uuid::new_v4()))
}

fn remove_plain_agent(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn is_ephemeral(exe: &Path) -> bool {
    exe.starts_with("/Volumes") || exe.iter().any(|part| part == "AppTranslocation")
}

fn supports_automatic_changes(identity: LoginIdentity, portable: bool) -> bool {
    identity == LoginIdentity::Release && !portable
}

fn automatic_bundle<'a>(exe: &'a Path, canonical_home: Option<&Path>) -> Option<&'a Path> {
    let in_applications = exe.starts_with("/Applications")
        || canonical_home.is_some_and(|home| exe.starts_with(home.join("Applications")));
    if exe.is_absolute() && !is_ephemeral(exe) && in_applications {
        app_bundle_for_executable(exe)
    } else {
        None
    }
}

fn matches_identifier(info: &plist::Value, identifier: &str) -> bool {
    info.as_dictionary()
        .and_then(|dict| dict.get("CFBundleIdentifier"))
        .and_then(plist::Value::as_string)
        == Some(identifier)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartAction {
    None,
    KeepSystemDisabled,
    TurnOff,
    Write,
    Keep,
}

fn start_action(
    plain: &PlainAgent,
    plain_status: ServiceStatus,
    bundled_status: ServiceStatus,
    first_run: bool,
    exe: &Path,
) -> StartAction {
    if plain_status == ServiceStatus::RequiresApproval {
        return StartAction::KeepSystemDisabled;
    }
    if bundled_status == ServiceStatus::RequiresApproval {
        return StartAction::TurnOff;
    }
    match plain {
        PlainAgent::Missing if first_run || bundled_status == ServiceStatus::Enabled => {
            StartAction::Write
        }
        PlainAgent::InvalidProgram(_) if bundled_status == ServiceStatus::Enabled => {
            StartAction::Write
        }
        PlainAgent::Known(program, ProgramStatus::Missing, _) if program.path != exe => {
            StartAction::Write
        }
        PlainAgent::Known(program, ProgramStatus::Executable, _)
            if program.old_label && program.path == exe =>
        {
            StartAction::Write
        }
        PlainAgent::Known(_, ProgramStatus::Executable, _) => StartAction::Keep,
        _ => StartAction::None,
    }
}

fn has_setting(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    Ok(SqliteSettingsRepository::get_raw(conn, key)?.is_some())
}

fn clear_setting(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

fn record_turning_off(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO settings (key, value) VALUES (?1, 'true')
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
        [AUTOSTART_OFF_PENDING_KEY],
    )?;
    clear_setting(&tx, AUTOSTART_FIRST_RUN_KEY)?;
    tx.commit()
}

struct LoginItems<'a> {
    path: PathBuf,
    identity: LoginIdentity,
    system: &'a dyn LoginItemSystem,
    #[cfg(test)]
    before_file_change: Option<&'a dyn Fn(&Path)>,
    #[cfg(test)]
    before_replace: Option<&'a dyn Fn(&Path) -> io::Result<()>>,
}

impl<'a> LoginItems<'a> {
    fn new(home: &Path, identity: LoginIdentity, system: &'a dyn LoginItemSystem) -> Self {
        Self {
            path: plain_agent_path(home, identity.bundle_id()),
            identity,
            system,
            #[cfg(test)]
            before_file_change: None,
            #[cfg(test)]
            before_replace: None,
        }
    }

    fn before_file_change(&self) {
        #[cfg(test)]
        if let Some(hook) = self.before_file_change {
            hook(&self.path);
        }
    }

    fn path_conflict(&self, reason: &str) -> AppError {
        AppError::Validation(format!(
            "Login item path conflict at {}: {reason}",
            self.path.display()
        ))
    }

    fn file_cleanup_deferred(&self, reason: &str) -> AppError {
        AppError::Validation(format!(
            "Login item cleanup is deferred at {} because {reason}",
            self.path.display()
        ))
    }

    fn reread_before_change(&self) -> PlainAgent {
        self.before_file_change();
        // Accept the brief race between this check and rename or unlink for DewClip's own path.
        PlainAgent::read(&self.path, self.identity.bundle_id())
    }

    fn write_plain_agent(
        &self,
        exe: &Path,
        expected_contents: Option<&[u8]>,
        require_missing_program: bool,
    ) -> AppResult<()> {
        let exe = exe.to_str().ok_or_else(|| {
            AppError::Validation("The executable path must be valid UTF-8".into())
        })?;
        fs::create_dir_all(self.path.parent().expect("LaunchAgent path has a parent"))?;
        let temp = temporary_agent_path(&self.path);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&temp)?;
        let result = (|| {
            file.set_permissions(Permissions::from_mode(0o644))?;
            file.write_all(plain_agent_plist(self.identity.bundle_id(), exe).as_bytes())?;
            file.sync_all()?;
            drop(file);
            if let Some(expected) = expected_contents {
                let current = self.reread_before_change();
                if current.owned_contents() != Some(expected) {
                    let reason = match current {
                        PlainAgent::Missing => "the file disappeared before it could be replaced",
                        PlainAgent::Unrecognized(reason) | PlainAgent::ReadFailed(reason) => reason,
                        _ => "the plist changed before it could be replaced",
                    };
                    return Err(self.path_conflict(reason));
                }
                if require_missing_program
                    && !matches!(current, PlainAgent::Known(_, ProgramStatus::Missing, _))
                {
                    return Err(
                        self.path_conflict("the original program is no longer confirmed missing")
                    );
                }
                #[cfg(test)]
                if let Some(hook) = self.before_replace {
                    hook(&self.path)?;
                }
                fs::rename(&temp, &self.path)?;
            } else {
                self.before_file_change();
                match rename_exclusive(&temp, &self.path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(self.path_conflict(
                            "a file appeared before the login item could be installed",
                        ));
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(())
        })();
        if result.is_err() {
            if let Err(error) = remove_plain_agent(&temp) {
                crate::error!("[autostart] Could not remove temporary plist: {error}");
            }
        }
        result
    }

    fn unregister(&self, status: ServiceStatus) -> AppResult<()> {
        let service_name = self.system.running_service_name();
        match unregister_action(status, service_name.as_deref()) {
            UnregisterAction::None => Ok(()),
            UnregisterAction::Defer => Err(AppError::Validation(
                "To finish cleaning up the old login item, quit DewClip completely and reopen it from Applications"
                    .into(),
            )),
            UnregisterAction::Unverifiable => Err(unverifiable_cleanup()),
            UnregisterAction::Unregister => self.system.unregister_bundled(),
        }
    }

    fn finish_turning_off(&self, conn: &Connection) -> AppResult<()> {
        let mut plain = PlainAgent::read(&self.path, self.identity.bundle_id());
        if plain.owned_contents().is_some() {
            plain = self.reread_before_change();
        }
        let file_cleanup = match plain {
            PlainAgent::Known(..) | PlainAgent::InvalidProgram(_) => {
                remove_plain_agent(&self.path).map_err(AppError::from)
            }
            PlainAgent::Missing => Ok(()),
            PlainAgent::Unrecognized(reason) => {
                crate::error!(
                    "[autostart] Leaving the login item at {} because {reason}",
                    self.path.display()
                );
                Ok(())
            }
            PlainAgent::ReadFailed(reason) => Err(self.file_cleanup_deferred(reason)),
        };
        let bundled_cleanup = self.unregister(self.system.bundled_status());
        if let Err(error) = file_cleanup {
            if let Err(error) = bundled_cleanup {
                crate::error!("[autostart] Could not unregister the bundled agent: {error}");
            }
            return Err(error);
        }
        bundled_cleanup?;
        clear_setting(conn, AUTOSTART_OFF_PENDING_KEY)?;
        Ok(())
    }

    fn turn_off(&self, conn: &mut Connection) -> AppResult<()> {
        if !has_setting(conn, AUTOSTART_OFF_PENDING_KEY)?
            && !has_setting(conn, AUTOSTART_FIRST_RUN_KEY)?
            && matches!(PlainAgent::read(&self.path, self.identity.bundle_id()), PlainAgent::Missing)
            && self.system.plain_status(&self.path) == ServiceStatus::NotRegistered
            && self.system.bundled_status() == ServiceStatus::NotRegistered
        {
            return Ok(());
        }
        record_turning_off(conn)?;
        self.finish_turning_off(conn)
    }

    fn reconcile(&self, conn: &mut Connection, exe: &Path) -> AppResult<()> {
        if has_setting(conn, AUTOSTART_OFF_PENDING_KEY)? {
            return self.finish_turning_off(conn);
        }
        let first_run = has_setting(conn, AUTOSTART_FIRST_RUN_KEY)?;
        let plain = PlainAgent::read(&self.path, self.identity.bundle_id());
        let bundled_status = self.system.bundled_status();
        if bundled_status == ServiceStatus::Unverifiable {
            return Err(unverifiable_cleanup());
        }
        if let PlainAgent::Unrecognized(reason) | PlainAgent::ReadFailed(reason) = plain {
            if bundled_status == ServiceStatus::RequiresApproval {
                return self.turn_off(conn);
            }
            return Err(AppError::Validation(format!(
                "Leaving the login item at {} because {reason}",
                self.path.display()
            )));
        }
        let plain_status = self.system.plain_status(&self.path);
        match start_action(&plain, plain_status, bundled_status, first_run, exe) {
            StartAction::None => match plain {
                PlainAgent::InvalidProgram(_) => Err(AppError::Validation(format!(
                    "Leaving the damaged DewClip login item at {} because no enabled bundled login item was found",
                    self.path.display()
                ))),
                _ => Ok(()),
            },
            StartAction::TurnOff => self.turn_off(conn),
            action @ (StartAction::KeepSystemDisabled | StartAction::Keep | StartAction::Write) => {
                if action == StartAction::Write {
                    let repairing_path = matches!(plain, PlainAgent::Known(_, ProgramStatus::Missing, _));
                    self.write_plain_agent(exe, plain.owned_contents(), repairing_path)?;
                }
                let status = self.system.bundled_status();
                if status == ServiceStatus::RequiresApproval && action != StartAction::KeepSystemDisabled {
                    return self.turn_off(conn);
                }
                if first_run {
                    clear_setting(conn, AUTOSTART_FIRST_RUN_KEY)?;
                }
                self.unregister(status)
            }
        }
    }

    fn enabled(&self, conn: &Connection) -> AppResult<bool> {
        if has_setting(conn, AUTOSTART_OFF_PENDING_KEY)? {
            return Ok(false);
        }
        Ok(plain_is_enabled(
            &PlainAgent::read(&self.path, self.identity.bundle_id()),
            self.system.plain_status(&self.path),
            self.system.bundled_status(),
        ))
    }

    fn enable(&self, conn: &Connection, exe: &Path) -> AppResult<()> {
        let plain = PlainAgent::read(&self.path, self.identity.bundle_id());
        if let PlainAgent::Unrecognized(reason) | PlainAgent::ReadFailed(reason) = plain {
            return Err(self.path_conflict(reason));
        }
        let expected = plain.owned_contents();
        let clear_pending = || {
            conn.execute(
                "DELETE FROM settings WHERE key IN (?1, ?2)",
                [AUTOSTART_FIRST_RUN_KEY, AUTOSTART_OFF_PENDING_KEY],
            )
        };
        if expected.is_some()
            && self.system.plain_status(&self.path) == ServiceStatus::RequiresApproval
        {
            clear_pending()?;
            return Err(AppError::Internal(APPROVAL_REQUIRED.into()));
        }
        self.write_plain_agent(exe, expected, false)?;
        clear_pending()?;
        let status = self.system.plain_status(&self.path);
        let cleanup = self.unregister(self.system.bundled_status());
        if status == ServiceStatus::RequiresApproval {
            if let Err(error) = cleanup {
                crate::error!("[autostart] Could not unregister the bundled agent: {error}");
            }
            return Err(AppError::Internal(APPROVAL_REQUIRED.into()));
        }
        cleanup
    }
}

pub(crate) fn reconcile_on_start(
    conn: &mut Connection,
    home: &Path,
    identifier: &str,
    identity: LoginIdentity,
) -> AppResult<()> {
    if !supports_automatic_changes(identity, is_portable()) {
        return Ok(());
    }
    let executable = std::env::current_exe()?;
    let exe = executable.canonicalize()?;
    if is_ephemeral(&executable) {
        return Ok(());
    }
    let Some(bundle) = automatic_bundle(&exe, home.canonicalize().ok().as_deref()) else {
        return Ok(());
    };
    let info = plist::Value::from_file(bundle.join("Contents/Info.plist"))
        .map_err(|error| AppError::Internal(error.to_string()))?;
    if !matches_identifier(&info, identifier) {
        return Ok(());
    }

    let bundled = BundledAgent::find(&exe, identity);
    LoginItems::new(home, identity, &bundled).reconcile(conn, &exe)
}

fn plain_is_enabled(
    plain: &PlainAgent,
    plain_status: ServiceStatus,
    bundled_status: ServiceStatus,
) -> bool {
    plain_status != ServiceStatus::RequiresApproval
        && bundled_status != ServiceStatus::RequiresApproval
        && matches!(plain, PlainAgent::Known(_, ProgramStatus::Executable, _))
}

pub(crate) fn launch_at_login(
    conn: &Connection,
    home: &Path,
    identity: LoginIdentity,
) -> AppResult<bool> {
    if is_portable() || has_setting(conn, AUTOSTART_OFF_PENDING_KEY)? {
        return Ok(false);
    }
    let bundled = BundledAgent::find(&std::env::current_exe()?, identity);
    LoginItems::new(home, identity, &bundled).enabled(conn)
}

pub(crate) fn set_launch_at_login(
    conn: &mut Connection,
    home: &Path,
    identity: LoginIdentity,
    enable: bool,
) -> AppResult<()> {
    if is_portable() {
        return Err(AppError::Validation(
            "Launch at login is unavailable in portable mode".into(),
        ));
    }
    let exe = std::env::current_exe()?;
    if !enable {
        let bundled = BundledAgent::find(&exe, identity);
        return LoginItems::new(home, identity, &bundled).turn_off(conn);
    }
    let canonical = exe.canonicalize()?;
    if is_ephemeral(&exe) || is_ephemeral(&canonical) {
        return Err(AppError::Validation(
            "Move DewClip to Applications before enabling launch at login".into(),
        ));
    }
    let bundled = BundledAgent::find(&canonical, identity);
    LoginItems::new(home, identity, &bundled).enable(conn, &canonical)
}

#[cfg(test)]
mod tests;
