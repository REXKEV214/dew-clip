use crate::app::tray;
use crate::database::{DbState, RECORDING_PAUSE_KEY};
use crate::error::{AppError, AppResult};
use crate::global_state::{MONITOR_PAUSE, PAUSE_USER};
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

pub struct RecordingPause(Mutex<UserPauseState>);

pub fn initialize(app: &AppHandle, repo: &SqliteSettingsRepository) {
    let pause = UserPauseState::restore(repo, wall_clock_ms());
    if pause.status.paused {
        MONITOR_PAUSE.lock().unwrap().pause(PAUSE_USER);
    }
    let timer = pause.status.resume_at.map(|_| pause.generation);
    app.manage(RecordingPause(Mutex::new(pause)));
    if let Some(generation) = timer {
        start_timer(app.clone(), generation);
    }
}

pub fn begin_exit(app: &AppHandle) {
    // 等待正在保存的操作结束，之后的定时器和菜单事件不再更改状态。
    if let Some(state) = app.try_state::<RecordingPause>() {
        state.0.lock().unwrap().exiting = true;
    }
}

#[tauri::command]
pub fn get_recording_pause_state(state: State<'_, RecordingPause>) -> RecordingPauseStatus {
    state.0.lock().unwrap().status
}

pub fn wall_clock_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn emit(app: &AppHandle, status: RecordingPauseStatus) {
    if let Err(error) = app.emit("recording-pause-changed", status) {
        crate::error!("Could not publish recording pause state: {error}");
    }
}

#[tauri::command]
pub fn pause_recording(app: AppHandle, duration_minutes: Option<i64>) -> AppResult<()> {
    if !matches!(duration_minutes, None | Some(5 | 15 | 60)) {
        return Err(AppError::Validation(
            "invalid recording pause duration".into(),
        ));
    }
    let state = app.state::<RecordingPause>();
    let generation = {
        let mut pause = state.0.lock().unwrap();
        if pause.exiting {
            return Err(AppError::Validation("pause_failed".into()));
        }
        MONITOR_PAUSE.lock().unwrap().pause(PAUSE_USER);
        let generation = pause.pause(wall_clock_ms(), duration_minutes);
        pause.save(&app.state::<DbState>().settings_repo);
        emit(&app, pause.status);
        generation
    };
    tray::refresh_tray(&app);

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
                .0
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

#[tauri::command]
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
    let mut pause = state.0.lock().unwrap();
    if !pause.can_resume(generation) {
        return false;
    }
    if force_resume || pause.is_expired(wall_clock_ms()) {
        pause.resume();
        pause.save(&app.state::<DbState>().settings_repo);
        #[cfg(target_os = "macos")]
        {
            let mut monitor = MONITOR_PAUSE.lock().unwrap();
            monitor.finish_user_pause(crate::infrastructure::macos_api::clipboard::change_count());
        }
        #[cfg(not(target_os = "macos"))]
        MONITOR_PAUSE.lock().unwrap().resume(PAUSE_USER);
        emit(app, pause.status);
    }
    let still_paused = pause.status.paused;
    drop(pause);
    tray::refresh_tray(app);
    still_paused
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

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
