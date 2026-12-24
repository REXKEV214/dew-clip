use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Listener, Manager};
use tokio::sync::{oneshot, Mutex};

use crate::app::history_fixture::{seed_history, HISTORY_ROWS};
use crate::app::window_manager::{focus_clipboard_window, hide_window_cmd};
use crate::app_state::AppDataDir;
use crate::database::DbState;
use crate::infrastructure::macos_api::window::is_clipboard_panel_visible;
use crate::infrastructure::repository::clipboard_repo::ClipboardRepository;

const DEV_ID: &str = "io.github.rexkev214.dewclip.dev";
const PROBE_LOG: &str = "history-probe.jsonl";
const FIXTURE_READY: &str = ".history-timing-ready";

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scenario {
    Top,
    Middle,
    Empty,
    Idle,
    Long,
    Rapid,
    Silent,
}

impl Scenario {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "1" | "top" => Ok(Self::Top),
            "middle" => Ok(Self::Middle),
            "empty" => Ok(Self::Empty),
            "idle" => Ok(Self::Idle),
            "long" => Ok(Self::Long),
            "rapid" => Ok(Self::Rapid),
            "silent" => Ok(Self::Silent),
            _ => Err(format!("Unknown DEWCLIP_SHOW_HIDE_SOAK scenario: {value}")),
        }
    }

    fn hidden_time(self) -> Duration {
        match self {
            Self::Idle => Duration::from_secs(180),
            Self::Long => Duration::from_secs(30),
            Self::Rapid => Duration::from_millis(40),
            _ => Duration::from_millis(250),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
struct AutomaticSoak {
    scenario: Scenario,
    cycles: u16,
}

impl AutomaticSoak {
    fn parse(scenario: &OsStr, cycles: Option<&OsStr>) -> Result<Self, String> {
        let scenario = scenario
            .to_str()
            .ok_or("DEWCLIP_SHOW_HIDE_SOAK must be valid Unicode")?;
        let scenario = Scenario::parse(scenario)?;
        let silent = matches!(scenario, Scenario::Silent);
        let cycles = match cycles {
            Some(value) => value
                .to_str()
                .and_then(|value| value.parse::<u16>().ok())
                .filter(|cycles| (1..=500).contains(cycles))
                .ok_or("DEWCLIP_SHOW_HIDE_SOAK_CYCLES must be an integer from 1 to 500")?,
            None if silent => 1,
            None => 50,
        };
        if silent && cycles != 1 {
            return Err("Silent startup requires exactly one soak cycle".into());
        }
        Ok(Self { scenario, cycles })
    }
}

pub(crate) struct Diagnostics {
    pub(crate) root: PathBuf,
    prepared_process_start_ms: Option<i64>,
    last_shown_ms: std::sync::atomic::AtomicI64,
    automatic: Option<AutomaticSoak>,
    cycle: Mutex<()>,
    samples: std::sync::Mutex<File>,
}

impl Diagnostics {
    pub(crate) fn from_env(identifier: &str, process_started_ms: i64) -> std::io::Result<Option<Self>> {
        Self::start(
            identifier,
            std::env::var("DEWCLIP_HISTORY_DIAGNOSTICS").as_deref() == Ok("1"),
            std::env::var_os("DEWCLIP_SHOW_HIDE_SOAK").as_deref(),
            std::env::var_os("DEWCLIP_SHOW_HIDE_SOAK_CYCLES").as_deref(),
            std::env::var_os("DEWCLIP_HISTORY_FIXTURE").as_deref(),
            matches!(std::env::var("DEWCLIP_HISTORY_START_KIND").as_deref(), Ok("cold" | "warm")),
            process_started_ms,
        )
    }

    pub(crate) fn observe_shows(app: &AppHandle) {
        use std::sync::atomic::Ordering;
        let shown = app.clone();
        app.listen("clipboard-shown", move |_| {
            let at = chrono::Utc::now().timestamp_millis();
            shown.state::<Diagnostics>().last_shown_ms.store(at, Ordering::Relaxed);
            let _ = shown.emit("debug-history-shown", at);
        });
        let hidden = app.clone();
        app.listen("clipboard-hidden", move |_| {
            hidden.state::<Diagnostics>().last_shown_ms.store(0, Ordering::Relaxed);
        });
    }

    pub(crate) fn record_startup_lock(&self, wait: Duration) {
        if let Err(error) = write_sample(self, serde_json::json!({
            "phase": "sqlite-lock-wait", "command": "startup-update-settings", "waitMs": wait.as_secs_f64() * 1000.0,
        })) {
            crate::error!("[history diagnostics] {error}");
        }
    }

    fn start(
        identifier: &str,
        enabled: bool,
        soak: Option<&OsStr>,
        cycles: Option<&OsStr>,
        fixture: Option<&OsStr>,
        timed: bool,
        process_started_ms: i64,
    ) -> std::io::Result<Option<Self>> {
        let automatic = match soak {
            Some(value) if value != "0" => match AutomaticSoak::parse(value, cycles) {
                Ok(soak) => Some(soak),
                Err(error) => {
                    eprintln!("[history diagnostics] {error}");
                    return Ok(None);
                }
            },
            _ => None,
        };
        if !enabled && automatic.is_none() && fixture.is_none() && !timed {
            return Ok(None);
        }
        if identifier != DEV_ID {
            eprintln!("[history diagnostics] History diagnostics require {DEV_ID}");
            return Ok(None);
        }
        if timed && fixture.is_none() {
            return Err(std::io::Error::other("Timed launches require a prepared DEWCLIP_HISTORY_FIXTURE"));
        }
        let prepared = fixture.map(|value| value.to_str().and_then(|s| uuid::Uuid::parse_str(s).ok())
            .ok_or_else(|| std::io::Error::other("DEWCLIP_HISTORY_FIXTURE must be a prepared fixture UUID")))
            .transpose()?;
        Self::create(identifier, automatic, prepared, process_started_ms).map(Some)
    }

    fn create(identifier: &str, automatic: Option<AutomaticSoak>, fixture: Option<uuid::Uuid>,
        process_started_ms: i64) -> std::io::Result<Self> {
        let root = diagnostic_root(identifier, fixture.unwrap_or_else(uuid::Uuid::new_v4))?;
        let samples = if fixture.is_some() {
            if !root.symlink_metadata()?.is_dir() || [FIXTURE_READY, "clipboard.db", PROBE_LOG].iter()
                .any(|name| !root.join(name).symlink_metadata().is_ok_and(|meta| meta.is_file())) {
                return Err(std::io::Error::other("Expected a prepared history diagnostics directory"));
            }
            OpenOptions::new().append(true).open(root.join(PROBE_LOG))?
        } else {
            create_diagnostic_directory(&root)?
        };
        eprintln!("[history diagnostics] {}", root.display());
        Ok(Self {
            root,
            prepared_process_start_ms: fixture.is_some().then_some(process_started_ms),
            last_shown_ms: 0.into(),
            automatic,
            cycle: Mutex::new(()),
            samples: std::sync::Mutex::new(samples),
        })
    }

    pub(crate) fn prepare_db(
        &self,
        conn: &mut Connection,
    ) -> Result<(), Box<dyn std::error::Error>> {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('app.onboarding_done', 'true')",
            [],
        )?;
        if self.automatic.is_some() && self.prepared_process_start_ms.is_none() {
            seed_history(
                conn,
                &self.root,
                HISTORY_ROWS,
                chrono::Utc::now().timestamp_millis(),
            )?;
        }
        let silent = self.automatic.is_some_and(|soak| matches!(soak.scenario, Scenario::Silent));
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('app.silent_start', ?1)",
            [if silent { "true" } else { "false" }],
        )?;
        Ok(())
    }
}

fn diagnostic_root(identifier: &str, id: uuid::Uuid) -> std::io::Result<PathBuf> {
    if identifier != DEV_ID {
        return Err(std::io::Error::other(format!("History diagnostics require {DEV_ID}")));
    }
    Ok(std::env::temp_dir().canonicalize()?.join(format!("{DEV_ID}-history-{id}")))
}

fn create_diagnostic_directory(root: &Path) -> std::io::Result<File> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(root)?;
    OpenOptions::new().create_new(true).write(true).open(root.join(PROBE_LOG))
}

pub(crate) fn prepare_timing_fixture(identifier: &str, rows: usize) -> crate::error::AppResult<uuid::Uuid> {
    let id = uuid::Uuid::new_v4();
    let root = diagnostic_root(identifier, id)?;
    create_diagnostic_directory(&root)?;
    let mut conn = crate::database::init_db(&root.join("clipboard.db").to_string_lossy())?;
    seed_history(&mut conn, &root, rows, chrono::Utc::now().timestamp_millis())
        .map_err(|error| crate::error::AppError::Internal(error.to_string()))?;
    drop(conn);
    File::create_new(root.join(FIXTURE_READY))?;
    Ok(id)
}

pub(crate) fn guard(
    handler: impl Fn(tauri::ipc::Invoke) -> bool,
) -> impl Fn(tauri::ipc::Invoke) -> bool {
    move |invoke| {
        if invoke
            .message
            .webview()
            .try_state::<Diagnostics>()
            .is_some()
            && !matches!(
                invoke.message.command(),
                "debug_history_status"
                    | "debug_history_sample"
                    | "debug_history_seed"
                    | "debug_history_copy"
                    | "debug_history_cycle"
                    | "get_settings"
                    | "get_clipboard_history"
                    | "search_clipboard_history"
                    | "get_clipboard_entry_states"
                    | "get_clipboard_content"
                    | "get_recording_pause_state"
                    | "get_sequential_queue"
                    | "get_appearance_state"
                    | "supports_liquid_glass"
                    | "get_translation_config"
                    | "check_macos_permissions"
                    | "check_clipboard_access"
                    | "get_pending_history_deletion"
                    | "list_history_sources"
                    | "list_favorites"
                    | "get_update_state"
                    | "take_incomplete_update"
                    | "get_file_icon"
                    | "get_executable_icon"
                    | "get_image_thumbnail"
                    | "get_video_thumbnail"
                    | "toggle_window_cmd"
                    | "hide_window_cmd"
                    | "escape_window_cmd"
                    | "activate_window_focus"
                    | "focus_clipboard_window"
                    | "acquire_blur_guard"
                    | "release_blur_guard"
            )
        {
            invoke
                .resolver
                .reject("Command unavailable in isolated history diagnostics");
            return true;
        }
        handler(invoke)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    log: PathBuf,
    automatic: Option<AutomaticSoak>,
    process_started_ms: Option<i64>,
    last_shown_ms: i64,
    start_kind: Option<String>,
}

#[tauri::command]
pub(crate) fn debug_history_status(app: AppHandle) -> Option<Status> {
    app.try_state::<Diagnostics>().map(|diagnostics| Status {
        log: diagnostics.root.join(PROBE_LOG),
        automatic: diagnostics.automatic,
        process_started_ms: diagnostics.prepared_process_start_ms,
        last_shown_ms: diagnostics.last_shown_ms.load(std::sync::atomic::Ordering::Relaxed),
        start_kind: std::env::var("DEWCLIP_HISTORY_START_KIND").ok().filter(|kind| matches!(kind.as_str(), "cold" | "warm")),
    })
}

fn active(app: &AppHandle) -> Result<tauri::State<'_, Diagnostics>, String> {
    let diagnostics = app
        .try_state::<Diagnostics>()
        .ok_or("History diagnostics are disabled")?;
    if app.config().identifier != DEV_ID
        || *app.state::<AppDataDir>().0.lock().unwrap() != diagnostics.root
    {
        return Err("History diagnostics require the isolated .dev directory".into());
    }
    Ok(diagnostics)
}

fn check_database(conn: &Connection, root: &Path) -> Result<(), String> {
    if conn.path().map(Path::new) != Some(root.join("clipboard.db").as_path()) {
        return Err("History diagnostics require the isolated database".into());
    }
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn debug_history_sample(
    app: AppHandle,
    sample: serde_json::Value,
) -> Result<(), String> {
    let diagnostics = active(&app)?;
    write_sample(&diagnostics, sample)
}

fn write_sample(diagnostics: &Diagnostics, sample: serde_json::Value) -> Result<(), String> {
    let line = sample.to_string();
    if line.len() > 8192 {
        return Err("History diagnostic sample is too large".into());
    }
    let mut samples = diagnostics.samples.lock().unwrap();
    writeln!(samples, "{line}").map_err(|error| error.to_string())
}

pub(crate) fn with_measured_db_lock<T>(
    app: &AppHandle,
    conn: &std::sync::Mutex<Connection>,
    command: &str,
    read: impl FnOnce(&Connection) -> T,
) -> Option<T> {
    let diagnostics = app.try_state::<Diagnostics>()?;
    let start = std::time::Instant::now();
    let conn = conn.lock().unwrap();
    let wait = start.elapsed();
    let result = read(&conn);
    drop(conn);
    if let Err(error) = write_sample(&diagnostics, serde_json::json!({
        "phase": "sqlite-lock-wait", "command": command, "waitMs": wait.as_secs_f64() * 1000.0,
    })) {
        crate::error!("[history diagnostics] {error}");
    }
    Some(result)
}

#[tauri::command(async)]
pub(crate) fn debug_history_seed(app: AppHandle, rows: usize) -> Result<usize, String> {
    let diagnostics = active(&app)?;
    if !(1..=HISTORY_ROWS).contains(&rows) {
        return Err(format!(
            "History fixture size must be 1–{HISTORY_ROWS} rows"
        ));
    }
    let db = app.state::<DbState>();
    {
        let _attachments = crate::database::ATTACHMENT_WRITERS.read().unwrap();
        let mut conn = db.conn.lock().unwrap();
        check_database(&conn, &diagnostics.root)?;
        seed_history(
            &mut conn,
            &diagnostics.root,
            rows,
            chrono::Utc::now().timestamp_millis(),
        )
        .map_err(|error| error.to_string())?;
    }
    app.emit("clipboard-changed", ())
        .map_err(|error| error.to_string())?;
    Ok(rows)
}

fn insert_copy(app: &AppHandle) -> Result<i64, String> {
    let diagnostics = active(app)?;
    let db = app.state::<DbState>();
    let timestamp = chrono::Utc::now().timestamp_millis();
    let id = {
        let conn = db.conn.lock().unwrap();
        check_database(&conn, &diagnostics.root)?;
        let content = format!("DewClip diagnostic copy {}", uuid::Uuid::new_v4());
        conn.execute(
            "INSERT INTO clipboard_history
                 (content_type, content, source_app, timestamp, preview, created_at, sort_at)
             VALUES ('text', ?1, 'DewClip Dev', ?2, ?1, ?2, ?2)",
            rusqlite::params![content, timestamp],
        )
        .map_err(|error| error.to_string())?;
        conn.last_insert_rowid()
    };
    let entry = db
        .repo
        .get_entry_by_id(id)?
        .ok_or("Diagnostic entry is missing")?;
    app.emit(
        "clipboard-updated",
        crate::services::clipboard::truncate_entry_for_ui(entry),
    )
    .map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command(async)]
pub(crate) fn debug_history_copy(app: AppHandle) -> Result<i64, String> {
    insert_copy(&app)
}

async fn await_panel_event(
    app: &AppHandle,
    event: &'static str,
    request: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let (send, receive) = oneshot::channel();
    let listener = app.once(event, move |_| {
        let _ = send.send(());
    });
    let result = match request() {
        Ok(()) => tokio::time::timeout(Duration::from_secs(5), receive)
            .await
            .map_err(|_| format!("Timed out waiting for {event}"))
            .and_then(|signal| signal.map_err(|error| error.to_string())),
        Err(error) => Err(error),
    };
    app.unlisten(listener);
    result
}

#[tauri::command]
pub(crate) async fn debug_history_cycle(app: AppHandle, scenario: Scenario) -> Result<(), String> {
    let diagnostics = active(&app)?;
    let _cycle = diagnostics
        .cycle
        .try_lock()
        .map_err(|_| "A history soak cycle is already active")?;
    if matches!(scenario, Scenario::Silent) {
        if is_clipboard_panel_visible() {
            return Err("Silent-start cycle requires a hidden panel".into());
        }
    } else {
        if !is_clipboard_panel_visible() {
            return Err("Show the panel before starting a soak cycle".into());
        }
        await_panel_event(&app, "clipboard-hidden", || {
            let handle = app.clone();
            app.run_on_main_thread(move || {
                if let Err(error) = hide_window_cmd(handle) {
                    crate::error!("[history diagnostics] hide failed: {error}");
                }
            })
            .map_err(|error| error.to_string())
        })
        .await?;
        // 隐藏后的计时与写库在 Rust 内完成，WebKit 暂停页面也不会中断。
        if matches!(scenario, Scenario::Top | Scenario::Middle) {
            tokio::time::sleep(Duration::from_millis(120)).await;
            insert_copy(&app)?;
        }
        tokio::time::sleep(scenario.hidden_time()).await;
    }
    await_panel_event(&app, "clipboard-shown", || {
        focus_clipboard_window(app.clone())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_soak_disables_diagnostics_even_when_the_probe_is_enabled() {
        assert!(Diagnostics::start(DEV_ID, true, Some(OsStr::new("invalid")), None, None, false, 0).unwrap().is_none());
    }

    #[test]
    fn non_dev_identity_disables_requested_diagnostics() {
        assert!(Diagnostics::start(
            "io.github.rexkev214.dewclip",
            false,
            Some(OsStr::new("top")),
            None,
            None, false, 0,
        )
        .unwrap().is_none());
    }

    #[test]
    fn long_soaks_wait_thirty_seconds_and_keep_the_default_cycle_counts() {
        let long = AutomaticSoak::parse(OsStr::new("long"), None).unwrap();
        assert_eq!(long.scenario.hidden_time(), Duration::from_secs(30));
        assert_eq!(long.cycles, 50);
        let silent = AutomaticSoak::parse(OsStr::new("silent"), None).unwrap();
        assert_eq!(silent.cycles, 1);
    }

    #[test]
    fn automatic_soaks_validate_cycle_overrides() {
        let parse = |value| AutomaticSoak::parse(OsStr::new("long"), Some(OsStr::new(value)));
        assert_eq!(parse("1").unwrap().cycles, 1);
        assert_eq!(parse("500").unwrap().cycles, 500);
        for invalid in ["0", "501", "2.5", ""] {
            assert!(parse(invalid).is_err());
        }
        assert!(AutomaticSoak::parse(OsStr::new("silent"), Some(OsStr::new("2"))).is_err());
    }

    #[test]
    fn diagnostics_require_the_dev_identity_and_their_own_database() {
        assert!(Diagnostics::create("io.github.rexkev214.dewclip", None, None, 0).is_err());
        let diagnostics = Diagnostics::create(DEV_ID, None, None, 0).unwrap();
        assert_eq!(diagnostics.prepared_process_start_ms, None);
        let db = Connection::open(diagnostics.root.join("clipboard.db")).unwrap();
        let unrelated = Connection::open_in_memory().unwrap();
        assert!(check_database(&db, &diagnostics.root).is_ok());
        assert!(check_database(&unrelated, &diagnostics.root).is_err());
        assert!(diagnostics.root.join(PROBE_LOG).is_file());
        diagnostics.record_startup_lock(Duration::from_millis(7));
        let sample: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(diagnostics.root.join(PROBE_LOG)).unwrap(),
        ).unwrap();
        assert_eq!(sample["command"], "startup-update-settings");
        assert_eq!(sample["waitMs"], 7.0);

        let root = diagnostics.root.clone();
        drop(db);
        drop(diagnostics);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn timed_launches_reopen_the_same_prepared_rows_and_use_each_process_start() {
        let id = prepare_timing_fixture(DEV_ID, 16).unwrap();
        let root = diagnostic_root(DEV_ID, id).unwrap();
        let token = id.to_string();
        let first_image = crate::app::history_fixture::image_path(&root, 0);
        let modified = first_image.metadata().unwrap().modified().unwrap();
        let rows = |conn: &Connection| {
            conn.prepare("SELECT id, created_at, content FROM clipboard_history ORDER BY id").unwrap()
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)))
                .unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        let db = root.join("clipboard.db");
        let baseline = rows(&Connection::open(&db).unwrap());
        assert_eq!(baseline.len(), 16);
        for (scenario, process_start) in [("silent", 100), ("top", 200)] {
            let diag = Diagnostics::start(DEV_ID, false, Some(OsStr::new(scenario)), None,
                Some(OsStr::new(&token)), true, process_start).unwrap().unwrap();
            assert_eq!(diag.root, root);
            assert_eq!(diag.prepared_process_start_ms, Some(process_start));
            let mut conn = crate::database::init_db(&db.to_string_lossy()).unwrap();
            diag.prepare_db(&mut conn).unwrap();
            assert_eq!(rows(&conn), baseline);
            assert_eq!(first_image.metadata().unwrap().modified().unwrap(), modified);
            let silent: String = conn.query_row("SELECT value FROM settings WHERE key='app.silent_start'", [], |r| r.get(0)).unwrap();
            assert_eq!(silent, (scenario == "silent").to_string());
        }
        assert!(Diagnostics::start(DEV_ID, true, None, None, None, true, 0).is_err());
        std::fs::remove_file(root.join(FIXTURE_READY)).unwrap();
        assert!(Diagnostics::create(DEV_ID, None, Some(id), 0).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
