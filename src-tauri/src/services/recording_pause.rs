use crate::app::tray;
use crate::database::{DbState, RECORDING_PAUSE_KEY};
use crate::error::{AppError, AppResult};
use crate::global_state::{MonitorPause, MONITOR_PAUSE, PAUSE_USER};
use crate::infrastructure::repository::settings_repo::{
    SettingsRepository, SqliteSettingsRepository,
};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

const MINUTE_MS: i64 = 60_000;

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingPauseStatus {
    pub paused: bool,
    pub resume_at: Option<i64>,
    pub save_failed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredPause {
    Recording,
    Paused,
    Until(i64),
}

impl RecordingPauseStatus {
    pub fn minutes_left(self, now: i64) -> Option<i64> {
        self.resume_at
            .map(|end| ((end - now).max(1) + MINUTE_MS - 1) / MINUTE_MS)
    }
}

#[derive(Default)]
struct UserPauseState {
    status: RecordingPauseStatus,
    generation: u64,
    exiting: bool,
}

impl UserPauseState {
    fn restore(repo: &SqliteSettingsRepository, now: i64) -> Self {
        let mut pause = Self::default();
        let stored = match repo.get(RECORDING_PAUSE_KEY) {
            Ok(None) => return pause,
            Ok(Some(value)) => serde_json::from_str::<StoredPause>(&value).ok(),
            Err(error) => {
                crate::error!("Reading recording pause: {error}");
                None
            }
        };
        match stored {
            Some(StoredPause::Recording) => {}
            Some(StoredPause::Until(end))
                if end > 0 && chrono::DateTime::from_timestamp_millis(end).is_some() =>
            {
                if end <= now {
                    pause.save(repo);
                } else {
                    pause.status.paused = true;
                    pause.status.resume_at = Some(end);
                }
            }
            Some(StoredPause::Paused) => {
                pause.pause(now, None);
            }
            _ => {
                // 不能确认用户已恢复时，保持暂停，等用户手动恢复。
                crate::error!("Invalid recording pause setting");
                pause.pause(now, None);
            }
        }
        pause
    }

    fn save(&mut self, repo: &SqliteSettingsRepository) {
        let stored = match (self.status.paused, self.status.resume_at) {
            (false, _) => StoredPause::Recording,
            (true, None) => StoredPause::Paused,
            (true, Some(end)) => StoredPause::Until(end),
        };
        let value =
            serde_json::to_string(&stored).expect("recording pause is a string or an integer");
        self.status.save_failed = match repo.set(RECORDING_PAUSE_KEY, &value) {
            Ok(()) => false,
            Err(error) => {
                crate::error!("Saving recording pause: {error}");
                true
            }
        };
    }

    fn pause(&mut self, now: i64, minutes: Option<i64>) -> u64 {
        self.generation += 1;
        self.status = RecordingPauseStatus {
            paused: true,
            resume_at: minutes.map(|m| now + m * MINUTE_MS),
            save_failed: false,
        };
        self.generation
    }

    fn is_expired(&self, now: i64) -> bool {
        self.status.resume_at.is_some_and(|end| end <= now)
    }

    fn can_resume(&self, generation: Option<u64>) -> bool {
        !self.exiting && self.status.paused && generation.is_none_or(|g| g == self.generation)
    }

    fn resume(&mut self) {
        self.status = RecordingPauseStatus::default();
        self.generation += 1;
    }

    fn next_check(&self, generation: u64, now: i64) -> Option<Duration> {
        if self.exiting || self.generation != generation {
            return None;
        }
        self.status
            .resume_at
            .map(|end| Duration::from_millis((end - now).clamp(1, 30_000) as u64))
    }
}

pub struct RecordingPause {
    state: Mutex<UserPauseState>,
    // 保存期间也要让菜单和面板读到已经生效的状态。
    shown: Mutex<RecordingPauseStatus>,
}

impl RecordingPause {
    fn new(state: UserPauseState) -> Self {
        Self {
            shown: Mutex::new(state.status),
            state: Mutex::new(state),
        }
    }

    fn shown(&self) -> RecordingPauseStatus {
        *self.shown.lock().unwrap()
    }

    fn pause(
        &self,
        monitor: &Mutex<MonitorPause>,
        minutes: Option<i64>,
        repo: &SqliteSettingsRepository,
        notify: impl Fn(RecordingPauseStatus),
    ) -> AppResult<u64> {
        let mut pause = self.state.lock().unwrap();
        if pause.exiting {
            return Err(AppError::Validation("pause_failed".into()));
        }
        monitor.lock().unwrap().pause(PAUSE_USER);
        let generation = pause.pause(wall_clock_ms(), minutes);
        self.show_and_save(&mut pause, repo, notify);
        Ok(generation)
    }

    fn check_pause(
        &self,
        generation: Option<u64>,
        force_resume: bool,
        resume_monitor: impl FnOnce(),
        repo: &SqliteSettingsRepository,
        notify: impl Fn(RecordingPauseStatus),
    ) -> bool {
        let mut pause = self.state.lock().unwrap();
        if !pause.can_resume(generation) {
            return false;
        }
        if !force_resume && !pause.is_expired(wall_clock_ms()) {
            return true;
        }
        resume_monitor();
        pause.resume();
        self.show_and_save(&mut pause, repo, notify);
        false
    }

    fn show_and_save(
        &self,
        pause: &mut UserPauseState,
        repo: &SqliteSettingsRepository,
        notify: impl Fn(RecordingPauseStatus),
    ) {
        let show = |status| {
            *self.shown.lock().unwrap() = status;
            notify(status);
        };
        show(pause.status);
        pause.save(repo);
        if pause.status.save_failed {
            show(pause.status);
        }
    }

    fn begin_exit(&self) {
        // 等待正在保存的操作结束，之后的定时器和菜单事件不再更改状态。
        self.state.lock().unwrap().exiting = true;
    }
}

pub fn initialize(app: &AppHandle, repo: &SqliteSettingsRepository) {
    let pause = UserPauseState::restore(repo, wall_clock_ms());
    if pause.status.paused {
        MONITOR_PAUSE.lock().unwrap().pause(PAUSE_USER);
    }
    let timer = pause.status.resume_at.map(|_| pause.generation);
    app.manage(RecordingPause::new(pause));
    if let Some(generation) = timer {
        start_timer(app.clone(), generation);
    }
}

pub fn begin_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<RecordingPause>() {
        state.begin_exit();
    }
}

#[tauri::command]
pub fn get_recording_pause_state(state: State<'_, RecordingPause>) -> RecordingPauseStatus {
    state.shown()
}

pub fn wall_clock_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn publish(app: &AppHandle, status: RecordingPauseStatus) {
    if let Err(error) = app.emit("recording-pause-changed", status) {
        crate::error!("Could not publish recording pause state: {error}");
    }
    tray::refresh_tray(app);
}

#[tauri::command(async)]
pub fn pause_recording(app: AppHandle, duration_minutes: Option<i64>) -> AppResult<()> {
    if !matches!(duration_minutes, None | Some(5 | 15 | 60)) {
        return Err(AppError::Validation(
            "invalid recording pause duration".into(),
        ));
    }
    let generation = app.state::<RecordingPause>().pause(
        &MONITOR_PAUSE,
        duration_minutes,
        &app.state::<DbState>().settings_repo,
        |status| publish(&app, status),
    )?;

    if duration_minutes.is_some() {
        start_timer(app, generation);
    }
    Ok(())
}

fn start_timer(app: AppHandle, generation: u64) {
    tauri::async_runtime::spawn(async move {
        loop {
            let delay = app
                .state::<RecordingPause>()
                .state
                .lock()
                .unwrap()
                .next_check(generation, wall_clock_ms());
            let Some(delay) = delay else { break };
            tokio::time::sleep(delay).await;
            if !check_pause(&app, Some(generation), false) {
                break;
            }
        }
    });
}

#[tauri::command(async)]
pub fn resume_recording(app: AppHandle) {
    check_pause(&app, None, true);
}

pub fn check_expired_pause(app: &AppHandle) {
    check_pause(app, None, false);
}

fn check_pause(app: &AppHandle, generation: Option<u64>, force_resume: bool) -> bool {
    let Some(state) = app.try_state::<RecordingPause>() else {
        return false;
    };
    let still_paused = state.check_pause(
        generation,
        force_resume,
        resume_monitor,
        &app.state::<DbState>().settings_repo,
        |status| publish(app, status),
    );
    if still_paused {
        tray::refresh_tray(app);
    }
    still_paused
}

fn resume_monitor() {
    let mut monitor = MONITOR_PAUSE.lock().unwrap();
    #[cfg(target_os = "macos")]
    monitor.finish_user_pause(crate::infrastructure::macos_api::clipboard::change_count());
    #[cfg(not(target_os = "macos"))]
    monitor.resume(PAUSE_USER);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::thread;

    fn database() -> (Arc<Mutex<rusqlite::Connection>>, SqliteSettingsRepository) {
        let conn = Arc::new(Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        crate::infrastructure::repository::migrations::run_migrations(&conn.lock().unwrap()).unwrap();
        let repo = SqliteSettingsRepository::new(conn.clone());
        (conn, repo)
    }

    #[test]
    fn pause_and_resume_are_visible_while_waiting_to_save() {
        let (conn, repo) = database();
        let state = RecordingPause::new(UserPauseState::default());
        let monitor = Mutex::new(MonitorPause::default());
        let (sent, received) = mpsc::channel();
        let notify = |status: RecordingPauseStatus| {
            assert_eq!(monitor.try_lock().unwrap().is_user_paused(), status.paused);
            sent.send(status).unwrap();
        };

        for paused in [true, false] {
            thread::scope(|threads| {
                let busy = conn.lock().unwrap();
                threads.spawn(|| {
                    if paused {
                        state.pause(&monitor, None, &repo, notify).unwrap();
                    } else {
                        let resume = || monitor.lock().unwrap().finish_user_pause(23);
                        assert!(!state.check_pause(None, true, resume, &repo, notify));
                    }
                });
                let status = received.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(status.paused, paused);
                assert!(state.state.try_lock().is_err());
                assert_eq!(state.shown().paused, paused);
                assert_eq!(monitor.try_lock().unwrap().is_user_paused(), paused);
                drop(busy);
            });
            assert_eq!(UserPauseState::restore(&repo, wall_clock_ms()).status.paused, paused);
        }
        assert_eq!(monitor.lock().unwrap().discard_through, Some(23));
        assert_eq!(repo.get(RECORDING_PAUSE_KEY).unwrap().as_deref(), Some(r#""recording""#));
    }

    #[test]
    fn exit_waits_for_the_current_save_then_rejects_pause_resume_and_timer() {
        let (conn, repo) = database();
        let state = RecordingPause::new(UserPauseState::default());
        let monitor = Mutex::new(MonitorPause::default());
        let (sent, received) = mpsc::channel();
        let notify = |status| sent.send(status).unwrap();

        let generation = thread::scope(|threads| {
            let busy = conn.lock().unwrap();
            let saving = threads.spawn(|| state.pause(&monitor, Some(5), &repo, notify).unwrap());
            let status = received.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(status.paused && status.resume_at.is_some());
            let exit = threads.spawn(|| state.begin_exit());
            assert!(!exit.is_finished());
            drop(busy);
            exit.join().unwrap();
            saving.join().unwrap()
        });

        assert!(state.pause(&monitor, None, &repo, notify).is_err());
        let resume = || monitor.lock().unwrap().finish_user_pause(29);
        assert!(!state.check_pause(None, true, resume, &repo, notify));
        assert!(!state.check_pause(Some(generation), false, resume, &repo, notify));
        assert!(state.state.lock().unwrap().next_check(generation, wall_clock_ms()).is_none());
        assert!(received.try_recv().is_err());
        assert!(monitor.lock().unwrap().is_user_paused());
        let saved = UserPauseState::restore(&repo, wall_clock_ms());
        assert!(saved.status.paused);
        assert_eq!(saved.status.resume_at, state.shown().resume_at);
    }

    fn open(path: &std::path::Path) -> SqliteSettingsRepository {
        SqliteSettingsRepository::new(Arc::new(Mutex::new(
            crate::database::init_db(path.to_str().unwrap()).unwrap(),
        )))
    }

    #[test]
    fn restart_restores_the_last_pause_or_resume_and_expires_by_wall_clock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clipboard.db");
        let mut pause = UserPauseState::restore(&open(&path), 1_000);
        assert!(!pause.status.paused);
        let old = pause.pause(1_000, Some(5));
        pause.save(&open(&path));
        pause.pause(2_000, None);
        pause.save(&open(&path));
        assert!(!pause.can_resume(Some(old)));
        pause.exiting = true;
        assert!(!pause.can_resume(None));
        assert!(pause.next_check(pause.generation, 2_000).is_none());

        let mut pause = UserPauseState::restore(&open(&path), 301_001);
        assert!(pause.status.paused);
        assert_eq!(pause.status.resume_at, None);
        pause.resume();
        pause.save(&open(&path));
        assert!(!UserPauseState::restore(&open(&path), 301_002).status.paused);
        pause.pause(400_000, Some(5));
        pause.save(&open(&path));
        let restored = UserPauseState::restore(&open(&path), 699_000);
        assert!(restored.status.paused);
        assert_eq!(restored.status.resume_at, Some(700_000));
        assert_eq!(
            restored.next_check(restored.generation, 699_000),
            Some(Duration::from_secs(1))
        );
        assert!(!UserPauseState::restore(&open(&path), 700_000).status.paused);
        assert!(!UserPauseState::restore(&open(&path), 690_000).status.paused);
    }

    #[test]
    fn damaged_pause_requires_manual_resume() {
        let dir = tempfile::tempdir().unwrap();
        let repo = open(&dir.path().join("clipboard.db"));
        for invalid in [
            "",
            "null",
            "{}",
            r#"{"until":-1}"#,
            r#"{"until":"soon"}"#,
            r#"{"until":9223372036854775807}"#,
        ] {
            repo.set(RECORDING_PAUSE_KEY, invalid).unwrap();
            let mut pause = UserPauseState::restore(&repo, 1_000);
            assert!(pause.status.paused);
            assert_eq!(pause.status.resume_at, None);
            pause.resume();
            pause.save(&repo);
            assert!(!UserPauseState::restore(&repo, 2_000).status.paused);
        }
    }

    #[test]
    fn unreadable_pause_does_not_prevent_startup_or_manual_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clipboard.db");
        let repo = open(&path);
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO settings VALUES (?, x'ff')",
                [RECORDING_PAUSE_KEY],
            )
            .unwrap();
        crate::app::setup::load_settings(&repo).unwrap();
        assert!(!repo.get_all().unwrap().contains_key(RECORDING_PAUSE_KEY));
        let mut pause = UserPauseState::restore(&repo, 1_000);
        assert!(pause.status.paused && pause.status.resume_at.is_none());
        pause.resume();
        pause.save(&repo);
        assert!(!UserPauseState::restore(&repo, 2_000).status.paused);
    }

    #[test]
    fn failed_writes_report_both_changes_and_keep_the_live_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clipboard.db");
        let writable = open(&path);
        let readonly = SqliteSettingsRepository::new(Arc::new(Mutex::new(
            crate::database::open_read_only(&path).unwrap(),
        )));
        let mut pause = UserPauseState::default();
        pause.pause(1_000, None);
        pause.save(&readonly);
        assert!(pause.status.paused && pause.status.save_failed);
        pause.save(&writable);
        assert!(!pause.status.save_failed);
        pause.resume();
        pause.save(&readonly);
        assert!(!pause.status.paused && pause.status.save_failed);
        assert!(UserPauseState::restore(&writable, 2_000).status.paused);
    }

    #[test]
    fn indefinite_pause_has_no_deadline_and_can_resume() {
        let mut pause = UserPauseState::default();
        let generation = pause.pause(1_000, None);
        assert!(pause.status.paused);
        assert!(!pause.is_expired(i64::MAX));
        assert_eq!(pause.next_check(generation, 1_000), None);
        pause.resume();
        assert!(!pause.status.paused);
    }

    #[test]
    fn wall_clock_expiry_and_replacement_ignore_the_old_timer() {
        let mut pause = UserPauseState::default();
        let old = pause.pause(1_000, Some(5));
        assert!(!pause.is_expired(300_999));
        assert!(pause.is_expired(301_000));
        assert_eq!(
            pause.next_check(old, 300_999),
            Some(Duration::from_millis(1))
        );
        let current = pause.pause(5_000, Some(15));
        assert_eq!(pause.next_check(old, 301_000), None);
        assert!(!pause.is_expired(301_000));
        assert!(pause.is_expired(905_000));
        pause.resume();
        assert_eq!(pause.next_check(current, 905_000), None);
    }
}
