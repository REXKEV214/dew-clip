use super::*;
use std::cell::Cell;
use std::io::Cursor;
use std::os::unix::fs::symlink;
use ServiceStatus::{Enabled, NotRegistered, RequiresApproval, Unverifiable};

struct TestSystem<'a> {
    plain: &'a dyn Fn(&Path) -> ServiceStatus,
    bundled: &'a dyn Fn() -> ServiceStatus,
    unregister: &'a dyn Fn() -> AppResult<()>,
    service_name: Option<&'a str>,
}

impl LoginItemSystem for TestSystem<'_> {
    fn plain_status(&self, path: &Path) -> ServiceStatus {
        (self.plain)(path)
    }

    fn bundled_status(&self) -> ServiceStatus {
        (self.bundled)()
    }

    fn unregister_bundled(&self) -> AppResult<()> {
        (self.unregister)()
    }

    fn running_service_name(&self) -> Option<OsString> {
        self.service_name.map(OsString::from)
    }
}

fn unregistered_system() -> TestSystem<'static> {
    TestSystem {
        plain: &|_| NotRegistered,
        bundled: &|| NotRegistered,
        unregister: &|| panic!("unregister called without a registration"),
        service_name: None,
    }
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("dewclip-login-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn executable(&self) -> PathBuf {
        let exe = self.0.join("dewclip");
        fs::copy("/usr/bin/true", &exe).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        exe
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove temporary login item directory");
    }
}

fn write_old_plist(path: &Path, executable: &Path) {
    let plist = plain_agent_plist(BUNDLE_ID, executable.to_str().unwrap())
        .replace(&format!("{BUNDLE_ID}.login"), BUNDLED_LABEL);
    fs::write(path, plist).unwrap();
}

#[test]
fn settings_read_and_late_startup_observe_the_completed_turn_off() {
    let dir = TestDirectory::new();
    let path = dir.0.join("login.db");
    let shared_db = crate::database::init_db(path.to_str().unwrap()).unwrap();
    let access = LoginItemAccess::new(DEV_BUNDLE_ID, path);
    let plist = plain_agent_path(&dir.0, DEV_BUNDLE_ID);
    write_plist_fixture(&plist, DEV_BUNDLE_ID, &dir.executable());
    let (entered, started) = std::sync::mpsc::channel();
    let (resume, proceed) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let access = &access;
        let home = &dir.0;
        let toggle = scope.spawn(move || access.with_items(home, DEV_BUNDLE_ID, |conn, home, identity| {
            entered.send(()).unwrap();
            proceed.recv().unwrap();
            LoginItems::new(home, identity, &BundledAgent::NotApplicable).turn_off(conn)
        }));
        started.recv().unwrap();
        let read = scope.spawn(|| access.with_items(home, DEV_BUNDLE_ID, |conn, home, identity| {
            assert!(!has_setting(conn, AUTOSTART_FIRST_RUN_KEY)?);
            launch_at_login(conn, home, identity)
        }));
        assert!(has_setting(&shared_db, AUTOSTART_FIRST_RUN_KEY).unwrap());
        resume.send(()).unwrap();
        toggle.join().unwrap().unwrap();
        assert!(!read.join().unwrap().unwrap());
    });
    let version = || shared_db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)).unwrap();
    let before = version();
    access.with_items(&dir.0, DEV_BUNDLE_ID, |conn, home, identity| {
        assert_eq!(conn.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, u64>(0))?, 5000);
        let items = LoginItems::new(home, identity, &BundledAgent::NotApplicable);
        assert!(!items.enabled(conn)?);
        items.turn_off(conn)
    }).unwrap();
    assert_eq!(version(), before);
    assert!(!plist.exists());
    assert!(!has_setting(&shared_db, AUTOSTART_OFF_PENDING_KEY).unwrap());
}

fn write_plist_fixture(path: &Path, bundle_id: &str, executable: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        plain_agent_plist(bundle_id, executable.to_str().unwrap()),
    )
    .unwrap();
}

#[test]
fn the_ampersand_in_the_app_path_stays_valid_xml() {
    let exe = "/Applications/Tools & Utilities/DewClip.app/Contents/MacOS/dewclip";
    let plist = plain_agent_plist(DEV_BUNDLE_ID, exe);
    assert!(plist.contains("<string>io.github.rexkev214.dewclip.dev.login</string>"));
    assert!(plist.contains("<string>io.github.rexkev214.dewclip.dev</string>"));
    assert!(plist.contains(
        "<string>/Applications/Tools &amp; Utilities/DewClip.app/Contents/MacOS/dewclip</string>"
    ));
    assert!(!plist.contains(exe));

    let value = plist::Value::from_reader(Cursor::new(plist)).unwrap();
    let dict = value.as_dictionary().unwrap();
    assert_eq!(dict["RunAtLoad"].as_boolean(), Some(true));
    assert_eq!(dict["LimitLoadToSessionType"].as_string(), Some("Aqua"));
    assert_eq!(dict["ProcessType"].as_string(), Some("Interactive"));
    let args = dict["ProgramArguments"].as_array().unwrap();
    assert_eq!(
        args,
        &[
            plist::Value::String(exe.into()),
            plist::Value::String("--minimized".into())
        ]
    );
    assert_eq!(parse_program(dict, false).unwrap().path, Path::new(exe));
    assert_eq!(
        plain_agent_path(Path::new("/home"), DEV_BUNDLE_ID),
        Path::new("/home/Library/LaunchAgents/io.github.rexkev214.dewclip.dev.autostart.plist"),
    );
}

#[test]
fn only_real_application_bundle_locations_qualify_for_automatic_changes() {
    assert!(supports_automatic_changes(LoginIdentity::Release, false));
    assert!(!supports_automatic_changes(
        LoginIdentity::Development,
        false
    ));
    assert!(!supports_automatic_changes(LoginIdentity::Release, true));
    let home = Path::new("/Users/kevin");
    for path in [
        "/Applications/DewClip.app/Contents/MacOS/dewclip",
        "/Applications/Utilities/DewClip.app/Contents/MacOS/dewclip",
        "/Users/kevin/Applications/tools/DewClip.app/Contents/MacOS/dewclip",
    ] {
        assert!(
            automatic_bundle(Path::new(path), Some(home)).is_some(),
            "{path}"
        );
    }
    for path in [
        "/Volumes/DewClip/Applications/DewClip.app/Contents/MacOS/dewclip",
        "/private/var/folders/AppTranslocation/one/d/DewClip.app/Contents/MacOS/dewclip",
        "/Applications/AppTranslocation/DewClip.app/Contents/MacOS/dewclip",
        "/Users/kevin/Downloads/Applications/DewClip.app/Contents/MacOS/dewclip",
        "/Users/another/Applications/DewClip.app/Contents/MacOS/dewclip",
        "/ApplicationsBackup/DewClip.app/Contents/MacOS/dewclip",
        "/Applications/DewClip.app/Contents/Resources/MacOS/dewclip",
        "/Applications/DewClip/Contents/MacOS/dewclip",
    ] {
        assert!(
            automatic_bundle(Path::new(path), Some(home)).is_none(),
            "{path}"
        );
    }
    let info = plist::Value::Dictionary(
        [(
            String::from("CFBundleIdentifier"),
            plist::Value::String(BUNDLE_ID.into()),
        )]
        .into_iter()
        .collect(),
    );
    assert!(matches_identifier(&info, BUNDLE_ID));
    assert!(!matches_identifier(&info, DEV_BUNDLE_ID));
}

#[test]
fn enabled_bundled_agent_gets_a_plain_agent_before_safe_cleanup() {
    let original = Path::new("/Applications/DewClip.app/Contents/MacOS/dewclip");
    assert_eq!(
        start_action(
            &PlainAgent::Missing,
            NotRegistered,
            Enabled,
            false,
            original
        ),
        StartAction::Write
    );
    assert_eq!(
        unregister_action(Enabled, None),
        UnregisterAction::Unregister
    );
    assert_eq!(
        unregister_action(
            Enabled,
            Some(OsStr::new("io.github.rexkev214.dewclip.login"))
        ),
        UnregisterAction::Unregister,
    );
    for status in [Enabled, RequiresApproval] {
        assert_eq!(
            unregister_action(status, Some(OsStr::new(BUNDLED_LABEL))),
            UnregisterAction::Defer
        );
    }
    assert_eq!(
        start_action(
            &PlainAgent::Missing,
            NotRegistered,
            NotRegistered,
            false,
            original
        ),
        StartAction::None
    );
    assert_eq!(
        unregister_action(NotRegistered, None),
        UnregisterAction::None
    );
}

#[test]
fn plain_approval_preserves_the_file_even_with_an_old_label() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = TestSystem {
        plain: &|_| RequiresApproval,
        bundled: &|| Enabled,
        unregister: &|| Ok(()),
        service_name: None,
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let path = &items.path;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_old_plist(&path, &exe);
    let original = fs::read(&path).unwrap();
    let mut conn = crate::database::init_db(":memory:").unwrap();
    assert!(!items.enabled(&conn).unwrap());
    items.reconcile(&mut conn, &exe).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    assert_eq!(
        start_action(
            &PlainAgent::Missing,
            ServiceStatus::RequiresApproval,
            NotRegistered,
            true,
            &exe
        ),
        StartAction::KeepSystemDisabled,
    );
}

#[test]
fn disabling_the_bundled_item_after_a_write_and_failed_unregister_removes_the_plain_agent() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = plain_agent_path(&dir.0, BUNDLE_ID);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    let status = Cell::new(Enabled);
    let unregister_calls = Cell::new(0);
    let system = TestSystem {
        bundled: &|| status.get(),
        unregister: &|| {
            let call = unregister_calls.get();
            unregister_calls.set(call + 1);
            if call == 0 {
                assert!(plain_is_enabled(
                    &PlainAgent::read(&path, BUNDLE_ID),
                    NotRegistered,
                    Enabled,
                ));
                return Err(AppError::Internal("unregister failed".into()));
            }
            assert!(!path.exists());
            if call == 1 {
                return Err(AppError::Internal("unregister still failed".into()));
            }
            status.set(NotRegistered);
            Ok(())
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let err = items.reconcile(&mut conn, &exe).unwrap_err();
    assert!(matches!(err, AppError::Internal(message) if message == "unregister failed"));
    assert!(path.is_file());
    assert!(items.enabled(&conn).unwrap());
    status.set(RequiresApproval);
    let err = items.reconcile(&mut conn, &exe).unwrap_err();
    assert!(matches!(err, AppError::Internal(message) if message == "unregister still failed"));
    assert!(!path.exists());
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(!has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    assert!(!items.enabled(&conn).unwrap());
    items.reconcile(&mut conn, &exe).unwrap();
    assert_eq!(unregister_calls.get(), 3);
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    items.reconcile(&mut conn, &exe).unwrap();
    assert!(!path.exists());
}

#[test]
fn bundled_approval_changing_after_the_write_removes_the_plain_agent_before_unregister() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = plain_agent_path(&dir.0, BUNDLE_ID);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    let checks = Cell::new(0);
    let system = TestSystem {
        bundled: &|| {
            let check = checks.get();
            checks.set(check + 1);
            match check {
                0 => {
                    assert!(!path.exists());
                    Enabled
                }
                1 => {
                    assert!(path.is_file());
                    RequiresApproval
                }
                2 => {
                    assert!(!path.exists());
                    RequiresApproval
                }
                _ => panic!("unexpected bundled status query"),
            }
        },
        unregister: &|| {
            assert!(!path.exists());
            Err(AppError::Internal("unregister failed".into()))
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let err = items.reconcile(&mut conn, &exe).unwrap_err();
    assert!(matches!(err, AppError::Internal(message) if message == "unregister failed"));
    assert_eq!(checks.get(), 3);
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(!has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
}

#[test]
fn unverifiable_bundled_agent_leaves_off_intent_until_registration_is_confirmed() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let missing = BundledAgent::find(&exe, LoginIdentity::Release);
    assert_eq!(missing.bundled_status(), Unverifiable);
    assert_eq!(ServiceStatus::from_system(0), NotRegistered);
    assert_eq!(ServiceStatus::from_system(3), Unverifiable);

    let mut conn = crate::database::init_db(":memory:").unwrap();
    let status = Cell::new(Unverifiable);
    let system = TestSystem {
        bundled: &|| status.get(),
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    assert!(items
        .turn_off(&mut conn)
        .unwrap_err()
        .to_string()
        .contains("deferred"));
    assert!(!items.path.exists());
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    status.set(NotRegistered);
    items.reconcile(&mut conn, &exe).unwrap();
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(!items.path.exists());
}

#[test]
fn release_mode_dev_configuration_uses_only_the_development_agent() {
    let identity = LoginIdentity::from_config(DEV_BUNDLE_ID, false);
    assert_eq!(identity, LoginIdentity::Development);
    assert_eq!(LoginIdentity::from_config(BUNDLE_ID, true), identity);
    assert_eq!(
        LoginIdentity::from_config(BUNDLE_ID, false),
        LoginIdentity::Release
    );
    let dir = TestDirectory::new();
    let exe = dir.executable();
    assert!(matches!(
        BundledAgent::find(&exe, identity),
        BundledAgent::NotApplicable
    ));
    let mut conn = crate::database::init_db(":memory:").unwrap();
    let production = plain_agent_path(&dir.0, BUNDLE_ID);
    write_plist_fixture(&production, BUNDLE_ID, &exe);
    let original = fs::read(&production).unwrap();
    reconcile_on_start(&mut conn, &dir.0, DEV_BUNDLE_ID, identity).unwrap();
    let system = unregistered_system();
    let items = LoginItems::new(&dir.0, identity, &system);
    assert!(!items.path.exists());
    assert_eq!(items.path, plain_agent_path(&dir.0, DEV_BUNDLE_ID));
    items.enable(&conn, &exe).unwrap();
    assert!(items.enabled(&conn).unwrap());
    items.turn_off(&mut conn).unwrap();
    assert!(!items.path.exists());
    assert_eq!(fs::read(&production).unwrap(), original);
}

#[test]
fn enabled_bundled_agent_repairs_a_damaged_regular_plist_but_preserves_other_files() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = plain_agent_path(&dir.0, BUNDLE_ID);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut conn = crate::database::init_db(":memory:").unwrap();
    let calls = Cell::new(0);
    let system = TestSystem {
        bundled: &|| Enabled,
        unregister: &|| {
            assert!(matches!(
                PlainAgent::read(&path, BUNDLE_ID),
                PlainAgent::Known(_, ProgramStatus::Executable, _)
            ));
            calls.set(calls.get() + 1);
            Ok(())
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let mut damaged = plist::Dictionary::new();
    damaged.insert("Label".into(), plist::Value::String(BUNDLED_LABEL.into()));
    plist::Value::Dictionary(damaged)
        .to_file_xml(&path)
        .unwrap();
    items.reconcile(&mut conn, &exe).unwrap();
    assert_eq!(calls.get(), 1);

    fs::write(&path, b"incomplete plist").unwrap();
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"incomplete plist");

    write_plist_fixture(&path, "other.bundle", &exe);
    let original = fs::read(&path).unwrap();
    assert!(items
        .reconcile(&mut conn, &exe)
        .unwrap_err()
        .to_string()
        .contains("no matching DewClip service label"));
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::remove_file(&path).unwrap();
    symlink(&exe, &path).unwrap();
    assert!(items
        .reconcile(&mut conn, &exe)
        .unwrap_err()
        .to_string()
        .contains("not a regular file"));
    assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert!(path.is_dir());
    assert_eq!(calls.get(), 1);
}

#[test]
fn manual_enable_checks_approval_before_replacing_existing_files_and_after_creating_new_files() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = plain_agent_path(&dir.0, BUNDLE_ID);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_old_plist(&path, &exe);
    let original = fs::read(&path).unwrap();
    let checks = Cell::new(0);
    let system = TestSystem {
        plain: &|query_path| {
            assert_eq!(query_path, path);
            let check = checks.get();
            checks.set(check + 1);
            if check == 0 {
                assert_eq!(fs::read(&path).unwrap(), original);
            } else {
                assert!(
                    matches!(PlainAgent::read(&path, BUNDLE_ID), PlainAgent::Known(program, ..) if !program.old_label)
                );
            }
            RequiresApproval
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let conn = crate::database::init_db(":memory:").unwrap();
    let error = items.enable(&conn, &exe).unwrap_err();
    assert!(matches!(error, AppError::Internal(message) if message == APPROVAL_REQUIRED));
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::remove_file(&path).unwrap();
    let error = items.enable(&conn, &exe).unwrap_err();
    assert!(matches!(error, AppError::Internal(message) if message == APPROVAL_REQUIRED));
    assert_eq!(checks.get(), 2);
}

#[test]
fn disabled_bundled_agent_records_off_intent_even_with_an_unconfirmed_plist() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = TestSystem {
        bundled: &|| RequiresApproval,
        service_name: Some(BUNDLED_LABEL),
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    fs::create_dir_all(items.path.parent().unwrap()).unwrap();
    symlink(&exe, &items.path).unwrap();
    let mut conn = crate::database::init_db(":memory:").unwrap();
    assert!(items
        .reconcile(&mut conn, &exe)
        .unwrap_err()
        .to_string()
        .contains("quit DewClip"));
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(!has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    assert_eq!(fs::read_link(&items.path).unwrap(), exe);

    let unregistered = Cell::new(false);
    let system = TestSystem {
        bundled: &|| RequiresApproval,
        unregister: &|| {
            unregistered.set(true);
            Ok(())
        },
        ..unregistered_system()
    };
    LoginItems::new(&dir.0, LoginIdentity::Release, &system)
        .reconcile(&mut conn, &exe)
        .unwrap();
    assert!(unregistered.get());
    assert_eq!(fs::read_link(&items.path).unwrap(), exe);
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
}

#[test]
fn off_retry_preserves_a_foreign_plist_replacing_the_deleted_file() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = plain_agent_path(&dir.0, BUNDLE_ID);
    let attempts = Cell::new(0);
    let system = TestSystem {
        bundled: &|| Enabled,
        unregister: &|| {
            let attempt = attempts.get();
            attempts.set(attempt + 1);
            if attempt == 0 {
                assert!(!path.exists());
                return Err(AppError::Internal("unregister failed".into()));
            }
            assert!(matches!(
                PlainAgent::read(&path, "other.bundle"),
                PlainAgent::Known(..)
            ));
            Ok(())
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    write_plist_fixture(&path, BUNDLE_ID, &exe);
    assert!(items.turn_off(&mut conn).is_err());
    assert!(!path.exists());
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());

    write_plist_fixture(&path, "other.bundle", &exe);
    let replacement = fs::read(&path).unwrap();
    items.reconcile(&mut conn, &exe).unwrap();
    assert_eq!(fs::read(&path).unwrap(), replacement);
    assert_eq!(attempts.get(), 2);
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    let error = items.enable(&conn, &exe).unwrap_err().to_string();
    assert!(error.contains("path conflict") && error.contains(path.to_str().unwrap()));
    assert_eq!(fs::read(&path).unwrap(), replacement);
    assert_eq!(attempts.get(), 2);
}

#[test]
fn off_intent_survives_a_plist_read_failure_until_the_file_can_be_removed() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let registered = Cell::new(true);
    let system = TestSystem {
        bundled: &|| {
            if registered.get() {
                Enabled
            } else {
                NotRegistered
            }
        },
        unregister: &|| {
            assert!(registered.replace(false));
            Ok(())
        },
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    let original = fs::read(&items.path).unwrap();
    let partial_plist = b"<plist><dict>";
    fs::write(&items.path, partial_plist).unwrap();
    let error = items.turn_off(&mut conn).unwrap_err().to_string();
    assert!(error.contains("cleanup is deferred"));
    assert!(!registered.get());
    assert_eq!(fs::read(&items.path).unwrap(), partial_plist);
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());

    fs::write(&items.path, original).unwrap();
    items.reconcile(&mut conn, &exe).unwrap();
    assert!(!items.path.exists());
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
}

#[test]
fn oversized_regular_plist_is_left_in_place_and_keeps_off_intent() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    let mut contents = fs::read(&items.path).unwrap();
    contents.resize(MAX_PLIST_BYTES, b' ');
    fs::write(&items.path, &contents).unwrap();
    assert!(matches!(
        PlainAgent::read(&items.path, BUNDLE_ID),
        PlainAgent::Known(..)
    ));

    contents.push(b' ');
    fs::write(&items.path, &contents).unwrap();
    let error = items.turn_off(&mut conn).unwrap_err().to_string();
    assert!(error.contains("cleanup is deferred") && error.contains("size limit"));
    assert_eq!(fs::read(&items.path).unwrap(), contents);
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert_eq!(fs::read(&items.path).unwrap(), contents);
    assert!(has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
}

#[test]
fn automatic_creation_keeps_a_file_that_appears_during_the_operation() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let foreign = plain_agent_plist("other.bundle", exe.to_str().unwrap());
    let hook = |path: &Path| {
        assert!(!path.exists());
        fs::write(path, &foreign).unwrap();
    };
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.before_file_change = Some(&hook);
    let mut conn = crate::database::init_db(":memory:").unwrap();

    let error = items.reconcile(&mut conn, &exe).unwrap_err().to_string();
    assert!(error.contains("path conflict") && error.contains("appeared"));
    assert_eq!(fs::read_to_string(&items.path).unwrap(), foreign);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
    assert!(has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
}

#[test]
fn automatic_replacement_does_not_recreate_a_concurrently_deleted_plist() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let hook = |path: &Path| fs::remove_file(path).unwrap();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.before_file_change = Some(&hook);
    fs::create_dir_all(items.path.parent().unwrap()).unwrap();
    write_old_plist(&items.path, &exe);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    clear_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap();

    let error = items.reconcile(&mut conn, &exe).unwrap_err().to_string();
    assert!(error.contains("disappeared"));
    assert!(!items.path.exists());
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        0
    );
}

#[test]
fn automatic_path_repair_preserves_a_plist_when_its_program_returns() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let other_exe = dir.0.join("other-dewclip");
    let system = unregistered_system();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    write_plist_fixture(&items.path, BUNDLE_ID, &other_exe);
    let original = fs::read(&items.path).unwrap();
    let restore = |path: &Path| {
        assert_eq!(fs::read(path).unwrap(), original);
        fs::hard_link(&exe, &other_exe).unwrap();
    };
    items.before_file_change = Some(&restore);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    clear_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap();

    let error = items.reconcile(&mut conn, &exe).unwrap_err().to_string();
    assert!(error.contains("original program is no longer confirmed missing"));
    assert_eq!(program_status(&other_exe), ProgramStatus::Executable);
    assert_eq!(fs::read(&items.path).unwrap(), original);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn manual_replacement_preserves_the_same_label_with_a_different_program_path() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let other_exe = dir.0.join("other-dewclip");
    fs::copy(&exe, &other_exe).unwrap();
    let system = unregistered_system();
    let changed = dir.0.join("replacement.plist");
    write_plist_fixture(&changed, BUNDLE_ID, &other_exe);
    let expected = fs::read(&changed).unwrap();
    let hook = |path: &Path| fs::rename(&changed, path).unwrap();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.before_file_change = Some(&hook);
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    let conn = crate::database::init_db(":memory:").unwrap();

    let error = items.enable(&conn, &exe).unwrap_err().to_string();
    assert!(error.contains("plist changed"));
    assert_eq!(fs::read(&items.path).unwrap(), expected);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
    assert!(has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
}

#[test]
fn replacement_keeps_a_working_plist_at_the_official_path_until_commit() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    fs::create_dir_all(items.path.parent().unwrap()).unwrap();
    write_old_plist(&items.path, &exe);
    let original = fs::read(&items.path).unwrap();
    let interrupt = |path: &Path| {
        assert_eq!(fs::read(path).unwrap(), original);
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "replacement interrupted",
        ))
    };
    items.before_replace = Some(&interrupt);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    clear_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap();

    let error = items.reconcile(&mut conn, &exe).unwrap_err().to_string();
    assert!(error.contains("replacement interrupted"));
    assert_eq!(fs::read(&items.path).unwrap(), original);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );

    items.before_replace = None;
    items.reconcile(&mut conn, &exe).unwrap();
    assert_eq!(
        fs::read_to_string(&items.path).unwrap(),
        plain_agent_plist(BUNDLE_ID, exe.to_str().unwrap()),
    );
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn replacement_preserves_a_format_change_with_the_same_label_and_program() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let changed = dir.0.join("replacement.plist");
    let hook = |path: &Path| fs::rename(&changed, path).unwrap();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.before_file_change = Some(&hook);
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    plist::Value::from_file(&items.path)
        .unwrap()
        .to_file_binary(&changed)
        .unwrap();
    let expected = fs::read(&changed).unwrap();
    let conn = crate::database::init_db(":memory:").unwrap();

    let error = items.enable(&conn, &exe).unwrap_err().to_string();
    assert!(error.contains("plist changed"));
    assert_eq!(fs::read(&items.path).unwrap(), expected);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn deletion_leaves_a_foreign_plist_seen_on_the_final_check() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let foreign = dir.0.join("replacement.plist");
    write_plist_fixture(&foreign, "other.bundle", &exe);
    let expected = fs::read(&foreign).unwrap();
    let hook = |path: &Path| fs::rename(&foreign, path).unwrap();
    let mut items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.before_file_change = Some(&hook);
    write_plist_fixture(&items.path, BUNDLE_ID, &exe);
    let mut conn = crate::database::init_db(":memory:").unwrap();

    items.turn_off(&mut conn).unwrap();
    assert_eq!(fs::read(&items.path).unwrap(), expected);
    assert_eq!(
        fs::read_dir(items.path.parent().unwrap()).unwrap().count(),
        1
    );
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
}

#[test]
fn automatic_writes_wait_for_confirmed_bundled_status() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let bundled = Cell::new(Unverifiable);
    let system = TestSystem {
        plain: &|_| Unverifiable,
        bundled: &|| bundled.get(),
        ..unregistered_system()
    };
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let mut conn = crate::database::init_db(":memory:").unwrap();
    assert!(items.reconcile(&mut conn, &exe).is_err());
    assert!(!items.path.exists());
    assert!(has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    bundled.set(NotRegistered);
    items.reconcile(&mut conn, &exe).unwrap();
    assert!(items.path.is_file());
    assert!(!has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());

    for old_exe in [&exe, &dir.0.join("missing-dewclip")] {
        write_old_plist(&items.path, old_exe);
        let old = fs::read(&items.path).unwrap();
        bundled.set(Unverifiable);
        assert!(items.reconcile(&mut conn, &exe).is_err());
        assert_eq!(fs::read(&items.path).unwrap(), old);
        bundled.set(NotRegistered);
        items.reconcile(&mut conn, &exe).unwrap();
        assert!(matches!(
            PlainAgent::read(&items.path, BUNDLE_ID),
            PlainAgent::Known(program, ProgramStatus::Executable, _) if !program.old_label && program.path == exe
        ));
    }
}

#[test]
fn unmigrated_old_plist_shows_on_and_can_be_turned_off() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let system = unregistered_system();
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let path = &items.path;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_old_plist(&path, &exe);
    let plain = PlainAgent::read(&path, BUNDLE_ID);
    assert!(
        matches!(&plain, PlainAgent::Known(program, ProgramStatus::Executable, _) if program.old_label)
    );
    let mut conn = crate::database::init_db(":memory:").unwrap();
    assert!(items.enabled(&conn).unwrap());
    items.turn_off(&mut conn).unwrap();
    assert!(!path.exists());
    assert!(!items.enabled(&conn).unwrap());
}

#[test]
fn automatic_repair_preserves_working_paths_and_unrecognized_plists() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let path = dir.0.join(BUNDLED_PLIST);
    let installed = Path::new("/Applications/DewClip.app/Contents/MacOS/dewclip");
    let planned = |current: &Path| {
        let plain = PlainAgent::read(&path, BUNDLE_ID);
        start_action(&plain, NotRegistered, NotRegistered, false, current)
    };
    write_old_plist(&path, &exe);
    assert_eq!(planned(installed), StartAction::Keep);
    assert_eq!(planned(&exe), StartAction::Write);
    write_plist_fixture(&path, BUNDLE_ID, &exe);
    assert_eq!(planned(&exe), StartAction::Keep);
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!plain_is_enabled(
        &PlainAgent::read(&path, BUNDLE_ID),
        NotRegistered,
        NotRegistered
    ));
    assert_eq!(planned(installed), StartAction::None);
    fs::remove_file(&exe).unwrap();
    assert_eq!(planned(installed), StartAction::Write);
    assert_eq!(planned(&exe), StartAction::None);
    fs::write(&path, "incomplete plist").unwrap();
    assert_eq!(planned(installed), StartAction::None);
    write_plist_fixture(&path, "other.bundle", &exe);
    assert_eq!(planned(installed), StartAction::None);
}

#[test]
fn manual_enable_preserves_symlinks_and_creates_regular_plists_with_mode_0644() {
    let dir = TestDirectory::new();
    let exe = dir.executable();
    let target = dir.0.join("other.plist");
    fs::write(&target, "leave in place").unwrap();
    let system = unregistered_system();
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    let path = &items.path;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    symlink(&target, &path).unwrap();
    let conn = crate::database::init_db(":memory:").unwrap();
    assert!(items
        .enable(&conn, &exe)
        .unwrap_err()
        .to_string()
        .contains("path conflict"));
    assert_eq!(fs::read_link(&path).unwrap(), target);
    assert_eq!(fs::read_to_string(&target).unwrap(), "leave in place");

    fs::remove_file(&path).unwrap();
    items.enable(&conn, &exe).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert!(matches!(
        PlainAgent::read(&path, BUNDLE_ID),
        PlainAgent::Known(_, ProgramStatus::Executable, _)
    ));
}

#[test]
fn only_a_fresh_database_queues_the_default_login_item() {
    use crate::database::LEGACY_AUTOSTART_PENDING_KEY;

    let dir = TestDirectory::new();
    let db = dir.0.join("clipboard.db");
    let db = db.to_str().unwrap();
    drop(crate::database::init_db(db).unwrap());
    let conn = crate::database::init_db(db).unwrap();
    assert!(has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    clear_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap();
    clear_setting(&conn, "app.hotkey").unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, 'true')",
        [LEGACY_AUTOSTART_PENDING_KEY],
    )
    .unwrap();
    drop(conn);
    let mut reopened = crate::database::init_db(db).unwrap();
    assert!(!has_setting(&reopened, AUTOSTART_FIRST_RUN_KEY).unwrap());
    assert!(!has_setting(&reopened, LEGACY_AUTOSTART_PENDING_KEY).unwrap());
    assert!(has_setting(&reopened, "app.hotkey").unwrap());
    let system = unregistered_system();
    let items = LoginItems::new(&dir.0, LoginIdentity::Release, &system);
    items.reconcile(&mut reopened, &dir.executable()).unwrap();
    assert!(!items.path.exists());
}

#[cfg(feature = "portable")]
#[test]
fn portable_build_never_touches_the_login_item() {
    let dir = TestDirectory::new();
    let identity = LoginIdentity::from_config(BUNDLE_ID, cfg!(debug_assertions));
    let path = plain_agent_path(&dir.0, identity.bundle_id());
    write_plist_fixture(&path, identity.bundle_id(), &dir.executable());
    let original = fs::read(&path).unwrap();
    let mut conn = crate::database::init_db(":memory:").unwrap();

    assert!(!launch_at_login(&conn, &dir.0, identity).unwrap());
    assert!(set_launch_at_login(&mut conn, &dir.0, identity, true).is_err());
    assert!(set_launch_at_login(&mut conn, &dir.0, identity, false).is_err());
    reconcile_on_start(&mut conn, &dir.0, BUNDLE_ID, identity).unwrap();

    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(has_setting(&conn, AUTOSTART_FIRST_RUN_KEY).unwrap());
    assert!(!has_setting(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap());
}
