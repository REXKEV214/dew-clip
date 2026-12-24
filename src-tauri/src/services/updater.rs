mod cache;
mod download;
pub(crate) use download::free_space;
mod http;
mod install;

use crate::app_state::SettingsState;
use crate::database::{DbState, AUTOSTART_OFF_PENDING_KEY};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::settings_repo::{
    SettingsRepository, SqliteSettingsRepository,
};
use crate::services::recording_pause::wall_clock_ms;
use cache::Ready;
pub(crate) use cache::UpdateCache;
use download::{Deferred, Transfer};
use http::{newer_than, CheckResult, Failure};
pub use install::{InstallError, InstallPreview};
use rusqlite::{params, Connection};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::watch;

pub const ENABLED_KEY: &str = "app.update_check_enabled";
pub const ONBOARDING_DONE_KEY: &str = "app.onboarding_done";
const CHECKED_KEY: &str = "app.update_last_checked_at";
const SKIPPED_KEY: &str = "app.update_skipped_version";
const ETAG_KEY: &str = "app.update_etag";
const RELEASE_KEY: &str = "app.update_cached_release";
const INSTALL_ATTEMPT_KEY: &str = "app.update_install_attempt";
const INSTALL_REMINDED_KEY: &str = "app.update_install_reminded";
const DOWNLOAD_RETRY_KEY: &str = "app.update_download_retry";
const STATUS_EVENT: &str = "update-status-changed";
const CHECK_INTERVAL_MS: i64 = 6 * 60 * 60 * 1000;
const FAILURE_BACKOFF: Duration = Duration::from_secs(3600);
const WAKE_DELAY: Duration = Duration::from_secs(10);

pub fn is_internal_setting(key: &str) -> bool {
    matches!(
        key,
        CHECKED_KEY
            | SKIPPED_KEY
            | ETAG_KEY
            | RELEASE_KEY
            | INSTALL_ATTEMPT_KEY
            | INSTALL_REMINDED_KEY
            | DOWNLOAD_RETRY_KEY
    )
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    version: Version,
    release_url: String,
    notes_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asset: Option<ReleaseAsset>,
}

impl Release {
    fn validate_cached(&mut self) {
        self.release_url = http::release_url(&self.release_url, http::RELEASES);
        self.asset = self
            .asset
            .take()
            .filter(|asset| http::valid_asset(asset, http::DOWNLOADS));
        if let Some(asset) = &mut self.asset {
            asset.sha256.make_ascii_lowercase();
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseAsset {
    size: u64,
    sha256: String,
    download_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckError {
    Offline,
    Timeout,
    RateLimited,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Idle,
    UpToDate,
    Available,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSnapshot {
    current_version: Version,
    checking: bool,
    status: Status,
    latest: Option<Release>,
    last_checked_at: Option<i64>,
    skipped_version: Option<Version>,
    available: bool,
    notice_version: Option<Version>,
    ready: Option<Release>,
    download: Option<DownloadStatus>,
    incomplete_install: bool,
    banner_dismissed: bool,
    error_kind: Option<CheckError>,
    retry_after_secs: Option<u64>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum DownloadStatus {
    Downloading {
        version: Version,
        received: u64,
        total: u64,
    },
    Deferred {
        version: Version,
        reason: Deferred,
    },
}

#[derive(Default)]
struct CachedCheck {
    checked_at: Option<i64>,
    release: Option<Release>,
    etag: Option<String>,
}

impl CachedCheck {
    fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let checked_at = SqliteSettingsRepository::get_raw(conn, CHECKED_KEY)?
            .and_then(|value| value.parse().ok());
        let release = SqliteSettingsRepository::get_raw(conn, RELEASE_KEY)?
            .filter(|json| json.len() as u64 <= cache::RELEASE_LIMIT)
            .and_then(|json| serde_json::from_str::<Option<Release>>(&json).ok());
        let etag = if release.is_some() && checked_at.is_some() {
            SqliteSettingsRepository::get_raw(conn, ETAG_KEY)?.filter(|etag| http::valid_etag(etag))
        } else {
            None
        };
        let release = release
            .flatten()
            .filter(|release| {
                release.version.pre.is_empty() && release.version.to_string().len() <= 128
            })
            .map(|mut release| {
                release.validate_cached();
                release
            });
        Ok(Self {
            checked_at,
            release,
            etag,
        })
    }

    fn save(&self, conn: &mut Connection) -> AppResult<()> {
        let tx = conn.transaction()?;
        let checked_at = self
            .checked_at
            .expect("time of completed update check")
            .to_string();
        let release = serde_json::to_string(&self.release)
            .map_err(|error| AppError::Internal(error.to_string()))?;
        for (key, value) in [
            (CHECKED_KEY, checked_at.as_str()),
            (RELEASE_KEY, release.as_str()),
        ] {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
                params![key, value],
            )?;
        }
        if let Some(etag) = &self.etag {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
                params![ETAG_KEY, etag],
            )?;
        } else {
            tx.execute("DELETE FROM settings WHERE key = ?", [ETAG_KEY])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn due(&self, now: i64) -> bool {
        self.checked_at
            .is_none_or(|last| now < last || now.saturating_sub(last) >= CHECK_INTERVAL_MS)
    }
}

type CheckReceiver = watch::Receiver<Option<UpdateSnapshot>>;

struct Request {
    etag: Option<String>,
    generation: u64,
    result: watch::Sender<Option<UpdateSnapshot>>,
}

struct ActiveDownload {
    release: Release,
    transfer: Arc<Transfer>,
    generation: u64,
    manual: bool,
}

#[derive(Deserialize, Serialize)]
struct DownloadDeferral {
    version: Version,
    reason: Deferred,
    retry_at_ms: i64,
}

#[derive(Default)]
struct UpdateProgress {
    verifying_cache: bool,
    cache: CachedCheck,
    onboarding_done: bool,
    skipped: Option<Version>,
    dismissed: Option<Version>,
    failure: Option<Failure>,
    failed_at_ms: Option<i64>,
    wake_until: Option<Instant>,
    in_flight: Option<CheckReceiver>,
    manual_check_requested: bool,
    active_download: Option<ActiveDownload>,
    queued_download: Option<Release>,
    deferred: Option<DownloadDeferral>,
    download_blocked: bool,
    ready: Option<Ready>,
    incomplete_install: bool,
    installing: bool,
    generation: u64,
}

impl UpdateProgress {
    fn save_onboarding_done(
        &mut self,
        settings: &impl SettingsRepository,
        value: &str,
    ) -> AppResult<()> {
        settings.set(ONBOARDING_DONE_KEY, value)?;
        self.onboarding_done = value == "true";
        Ok(())
    }

    fn latest(&self, current: &Version) -> Option<&Release> {
        let remote = self
            .cache
            .release
            .as_ref()
            .filter(|release| newer_than(&release.version, current));
        let ready = self.ready.as_ref().map(|ready| &ready.release);
        match (remote, ready) {
            (Some(remote), Some(ready)) if newer_than(&ready.version, &remote.version) => {
                Some(ready)
            }
            (remote, ready) => remote.or(ready),
        }
    }

    fn eligible(&self, current: &Version) -> Option<&Release> {
        self.latest(current).filter(|release| {
            self.skipped
                .as_ref()
                .is_none_or(|skipped| newer_than(&release.version, skipped))
        })
    }

    fn available(&self, current: &Version) -> Option<&Release> {
        let latest = self.eligible(current).filter(|release| {
            !self.active_download.as_ref().is_some_and(|active| {
                active.generation == self.generation && active.release.version == release.version
            })
        });
        if let Some(ready) = &self.ready {
            return latest
                .filter(|release| {
                    newer_than(&release.version, &ready.release.version)
                        && (release.asset.is_none()
                            || self
                                .deferred
                                .as_ref()
                                .is_some_and(|deferred| deferred.version == release.version))
                })
                .or(Some(&ready.release));
        }
        latest
    }

    fn download_status(&self) -> Option<DownloadStatus> {
        if let Some(active) = &self.active_download {
            if active.generation == self.generation {
                return Some(DownloadStatus::Downloading {
                    version: active.release.version.clone(),
                    received: active.transfer.received.load(Ordering::Relaxed),
                    total: active
                        .release
                        .asset
                        .as_ref()
                        .expect("active download asset")
                        .size,
                });
            }
        }
        self.deferred
            .as_ref()
            .map(|deferred| DownloadStatus::Deferred {
                version: deferred.version.clone(),
                reason: deferred.reason,
            })
    }

    fn snapshot(&self, current: &Version) -> UpdateSnapshot {
        if self.verifying_cache {
            return Self::default().snapshot(current);
        }
        let latest = self.latest(current);
        let notice = self.available(current);
        let status = if self.failure.is_some() {
            Status::Error
        } else if latest.is_some() {
            Status::Available
        } else if self.cache.checked_at.is_some() {
            Status::UpToDate
        } else {
            Status::Idle
        };
        UpdateSnapshot {
            current_version: current.clone(),
            checking: self.in_flight.is_some(),
            status,
            latest: latest.cloned().map(|mut release| {
                if self.download_blocked {
                    release.asset = None;
                }
                release
            }),
            last_checked_at: self.cache.checked_at,
            skipped_version: self.skipped.clone(),
            available: notice.is_some(),
            notice_version: notice.map(|release| release.version.clone()),
            ready: self.ready.as_ref().map(|ready| ready.release.clone()),
            download: self.download_status(),
            incomplete_install: self.incomplete_install,
            banner_dismissed: notice
                .or(latest)
                .is_some_and(|release| Some(&release.version) == self.dismissed.as_ref()),
            error_kind: self.failure.as_ref().map(|failure| failure.kind),
            retry_after_secs: self
                .failure
                .as_ref()
                .and_then(|failure| failure.retry_after)
                .map(|delay| delay.as_secs()),
        }
    }

    fn begin(
        &mut self,
        manual: bool,
        now_ms: i64,
        now: Instant,
    ) -> Option<(CheckReceiver, Option<Request>)> {
        if self.verifying_cache {
            return None;
        }
        if let Some(receiver) = &self.in_flight {
            self.manual_check_requested |= manual;
            return manual.then(|| (receiver.clone(), None));
        }
        if !manual
            && (!self.onboarding_done
                || !self.backoff_remaining(now_ms).is_zero()
                || !self.cache.due(now_ms)
                || self.wake_until.is_some_and(|until| now < until))
        {
            return None;
        }
        let (result, receiver) = watch::channel(None);
        self.in_flight = Some(receiver.clone());
        self.manual_check_requested = manual;
        Some((
            receiver,
            Some(Request {
                etag: self.cache.etag.clone(),
                generation: self.generation,
                result,
            }),
        ))
    }

    fn backoff_remaining(&mut self, now_ms: i64) -> Duration {
        let Some(failed_at) = &mut self.failed_at_ms else {
            return Duration::ZERO;
        };
        // Start a fresh delay on rollback instead of waiting for the old clock time.
        *failed_at = (*failed_at).min(now_ms);
        let elapsed = Duration::from_millis(now_ms.saturating_sub(*failed_at) as u64);
        let backoff = self
            .failure
            .as_ref()
            .and_then(|failure| failure.retry_after)
            .unwrap_or_default()
            .max(FAILURE_BACKOFF);
        backoff.saturating_sub(elapsed)
    }

    fn next_poll(&mut self, current: &Version, now_ms: i64, now: Instant) -> Option<Duration> {
        if self.verifying_cache || !self.onboarding_done || self.in_flight.is_some() {
            return None;
        }
        let remaining = |at: i64| Duration::from_millis(at.saturating_sub(now_ms).max(0) as u64);
        let daily = self.cache.checked_at.filter(|last| *last <= now_ms)
            .map_or(Duration::ZERO, |last| remaining(last.saturating_add(CHECK_INTERVAL_MS)));
        let mut delay = daily.max(self.backoff_remaining(now_ms));
        if let Some((_, retry)) = self.next_download(current, now_ms) {
            delay = delay.min(retry);
        }
        Some(delay.max(self.wake_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now))))
    }

    fn finish(&mut self, result: Result<CheckResult, Failure>, now: i64, conn: &mut Connection) {
        let checked_at = Some(now);
        let next = result.and_then(|checked| {
            let cache = match checked {
                CheckResult::Fresh { release, etag } => CachedCheck {
                    checked_at,
                    release,
                    etag,
                },
                CheckResult::Unchanged if self.cache.etag.is_some() => CachedCheck {
                    checked_at,
                    release: self.cache.release.clone(),
                    etag: self.cache.etag.clone(),
                },
                CheckResult::Unchanged => {
                    return Err(Failure::new(CheckError::Failed, "304 without an ETag"))
                }
            };
            cache.save(conn).map_err(|error| {
                crate::error!("Could not store update status: {error}");
                Failure::new(CheckError::Failed, "could not store update status")
            })?;
            Ok(cache)
        });
        match next {
            Ok(cache) => {
                self.cache = cache;
                self.deferred = self.deferred.take().filter(|deferred| {
                    self.cache.release.as_ref().is_some_and(|release| {
                        release.asset.is_some() && release.version == deferred.version
                    })
                });
                self.failure = None;
                self.failed_at_ms = None;
                crate::info!("Update check completed");
            }
            Err(failure) => {
                crate::error!("Update check: {}", failure.detail);
                self.failure = Some(failure);
                self.failed_at_ms = Some(now);
            }
        }
    }

    fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.queued_download = None;
        self.deferred = None;
        self.in_flight = None;
        self.manual_check_requested = false;
        if let Some(active) = &self.active_download {
            active.transfer.cancel();
        }
    }

    fn clear_downloads(&mut self, cache: &UpdateCache) -> std::io::Result<()> {
        self.cancel();
        self.ready = None;
        self.incomplete_install = false;
        cache.clear()
    }

    fn disable(&mut self, conn: &mut Connection, cache: &UpdateCache) -> AppResult<()> {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?, 'false')",
            [ENABLED_KEY],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE key IN (?, ?, ?, ?)",
            [CHECKED_KEY, ETAG_KEY, RELEASE_KEY, DOWNLOAD_RETRY_KEY],
        )?;
        tx.commit()?;
        self.cache = CachedCheck::default();
        self.failure = None;
        self.failed_at_ms = None;
        self.dismissed = None;
        self.clear_downloads(cache)?;
        Ok(())
    }

    fn reset(&mut self, conn: &mut Connection, cache: &UpdateCache) -> AppResult<()> {
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM settings WHERE key NOT IN (?1, ?2)",
            [AUTOSTART_OFF_PENDING_KEY, crate::database::RECORDING_PAUSE_KEY],
        )?;
        crate::database::seed_defaults(&tx)?;
        tx.commit()?;
        let cleared = self.clear_downloads(cache);
        *self = Self {
            verifying_cache: self.verifying_cache,
            generation: self.generation,
            active_download: self.active_download.take(),
            installing: self.installing,
            download_blocked: self.download_blocked,
            ..Self::default()
        };
        cleared?;
        Ok(())
    }

    fn take_incomplete_install(&mut self, conn: &Connection) -> rusqlite::Result<Option<Release>> {
        if !self.incomplete_install {
            return Ok(None);
        }
        let Some(ready) = &self.ready else {
            return Ok(None);
        };
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
            params![INSTALL_REMINDED_KEY, ready.release.version.to_string()],
        )?;
        self.incomplete_install = false;
        Ok(Some(ready.release.clone()))
    }

    fn download_delay(&self, release: &Release, now_ms: i64) -> Option<Duration> {
        if self.verifying_cache || self.download_blocked || release.asset.is_none()
            || self.ready.as_ref().is_some_and(|ready| !newer_than(&release.version, &ready.release.version)) {
            return None;
        }
        let delay = self.deferred.as_ref().filter(|d| d.version == release.version)
            .map_or(0, |d| d.retry_at_ms.saturating_sub(now_ms).max(0));
        Some(Duration::from_millis(delay as u64))
    }

    fn next_download(&self, current: &Version, now_ms: i64) -> Option<(&Release, Duration)> {
        if self.in_flight.is_some() || self.active_download.is_some() || self.installing {
            return None;
        }
        let release = self.eligible(current)?;
        Some((release, self.download_delay(release, now_ms)?))
    }

    fn scheduled_download(&self, current: &Version, now_ms: i64) -> Option<Release> {
        let (release, delay) = self.next_download(current, now_ms)?;
        delay.is_zero().then(|| release.clone())
    }

    fn begin_download(
        &mut self,
        release: Release,
        manual: bool,
        now_ms: i64,
    ) -> Option<Arc<Transfer>> {
        let delay = self.download_delay(&release, now_ms)?;
        if !manual && !delay.is_zero() {
            return None;
        }
        if let Some(active) = &self.active_download {
            if manual
                && (active.generation != self.generation
                    || !active.manual
                    || active.release.version != release.version)
            {
                active.transfer.cancel();
                self.queued_download = Some(release);
            }
            return None;
        }
        if self.installing {
            if manual {
                self.queued_download = Some(release);
            }
            return None;
        }
        let transfer = Arc::new(Transfer::default());
        self.active_download = Some(ActiveDownload {
            release,
            transfer: transfer.clone(),
            generation: self.generation,
            manual,
        });
        Some(transfer)
    }

    fn finish_download(
        &mut self,
        cache: &UpdateCache,
        result: Result<cache::Part, Deferred>,
        conn: &Connection,
        now_ms: i64,
    ) -> Option<Release> {
        let active = self.active_download.take().expect("completed download");
        // 文件和清单只由持有当前 generation 的任务提交。
        if active.generation == self.generation
            && !active.transfer.cancelled.load(Ordering::Relaxed)
        {
            match result.and_then(|part| {
                cache
                    .commit(active.release.clone(), part)
                    .map_err(|_| Deferred::Storage)
            }) {
                Ok(ready) => {
                    self.ready = Some(ready);
                    self.incomplete_install = false;
                    self.deferred = None;
                }
                Err(reason) => {
                    self.deferred = Some(DownloadDeferral {
                        version: active.release.version,
                        reason,
                        retry_at_ms: now_ms.saturating_add(FAILURE_BACKOFF.as_millis() as i64),
                    });
                }
            }
            if self.save_download_retry(conn).is_err() {
                crate::error!("Could not store update download retry");
            }
        }
        self.queued_download.take()
    }

    fn save_download_retry(&self, conn: &Connection) -> AppResult<()> {
        if let Some(deferred) = &self.deferred {
            let value = serde_json::to_string(deferred)
                .map_err(|error| AppError::Internal(error.to_string()))?;
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
                params![DOWNLOAD_RETRY_KEY, value],
            )?;
        } else {
            conn.execute("DELETE FROM settings WHERE key = ?", [DOWNLOAD_RETRY_KEY])?;
        }
        Ok(())
    }

    fn invalidate_ready(&mut self, cache: &UpdateCache) -> bool {
        let Some(ready) = self.ready.as_ref() else {
            return false;
        };
        if cache.unchanged(ready) {
            return false;
        }
        self.remove_ready(cache);
        true
    }

    fn remove_ready(&mut self, cache: &UpdateCache) {
        if let Some(ready) = self.ready.take() {
            if cache.forget(&ready.release.version).is_err() {
                crate::error!("Update cache cleanup failed");
            }
            if self.cache.release.is_none() {
                self.cache.release = Some(ready.release);
                self.cache.etag = None;
            }
        }
        self.incomplete_install = false;
    }
}

pub struct UpdateState {
    current: Version,
    progress: Mutex<UpdateProgress>,
    cache: UpdateCache,
    initialized: watch::Sender<bool>,
    schedule_changed: tokio::sync::Notify,
}

pub(crate) struct StartupVerification {
    skipped: Option<Version>,
    unreminded: Option<Version>,
    generation: u64,
}

impl UpdateState {
    pub(crate) fn read_settings(
        current: Version,
        conn: &Connection,
        cache: UpdateCache,
    ) -> rusqlite::Result<(Self, StartupVerification)> {
        let skipped = SqliteSettingsRepository::get_raw(conn, SKIPPED_KEY)?;
        let version = skipped
            .as_deref()
            .and_then(http::parse_version)
            .filter(|skipped| newer_than(skipped, &current));
        if skipped.is_some() && version.is_none() {
            conn.execute("DELETE FROM settings WHERE key = ?", [SKIPPED_KEY])?;
        }
        let raw_attempt = SqliteSettingsRepository::get_raw(conn, INSTALL_ATTEMPT_KEY)?;
        let attempt = raw_attempt
            .as_deref()
            .and_then(http::parse_version)
            .filter(|version| newer_than(version, &current));
        if raw_attempt.is_some() && attempt.is_none() {
            conn.execute(
                "DELETE FROM settings WHERE key IN (?, ?)",
                [INSTALL_ATTEMPT_KEY, INSTALL_REMINDED_KEY],
            )?;
        }
        let mut checked = CachedCheck::load(conn)?;
        if SqliteSettingsRepository::get_raw(conn, ENABLED_KEY)?.as_deref() == Some("false") {
            // A manual download can still be ready while checks are off.
            checked = CachedCheck::default();
        }
        let reminded = SqliteSettingsRepository::get_raw(conn, INSTALL_REMINDED_KEY)?
            .as_deref()
            .and_then(http::parse_version);
        let verification = StartupVerification {
            skipped: version.clone(),
            unreminded: attempt.filter(|attempt| Some(attempt) != reminded.as_ref()),
            generation: 0,
        };
        let deferred = SqliteSettingsRepository::get_raw(conn, DOWNLOAD_RETRY_KEY)?
            .and_then(|value| serde_json::from_str::<DownloadDeferral>(&value).ok())
            .filter(|deferred| {
                cache.usable
                    && newer_than(&deferred.version, &current)
                    && checked.release.as_ref().is_some_and(|release| {
                        release.asset.is_some() && release.version == deferred.version
                    })
            });
        let download_blocked = !cache.usable;
        if download_blocked {
            crate::error!("Update cache is unavailable for this run");
        }
        let state = Self {
            current,
            cache,
            initialized: watch::channel(false).0,
            schedule_changed: Default::default(),
            progress: Mutex::new(UpdateProgress {
                verifying_cache: true,
                cache: checked,
                onboarding_done: SqliteSettingsRepository::get_raw(conn, ONBOARDING_DONE_KEY)?
                    .as_deref()
                    == Some("true"),
                skipped: version,
                download_blocked,
                deferred,
                ..Default::default()
            }),
        };
        Ok((state, verification))
    }

    fn verify_cache(&self, startup: &StartupVerification) -> Option<Ready> {
        self.cache
            .load(&self.current, startup.skipped.as_ref())
            .unwrap_or_else(|error| {
                crate::error!("Update cache could not be loaded: {error}");
                None
            })
    }

    fn finish_startup(
        &self,
        startup: StartupVerification,
        ready: Option<Ready>,
        publish: impl FnOnce(&UpdateSnapshot),
    ) {
        let mut progress = self.progress.lock().unwrap();
        if progress.generation == startup.generation {
            if let Some(ready) = ready {
                progress.incomplete_install =
                    startup.unreminded.as_ref() == Some(&ready.release.version);
                progress.deferred = progress.deferred.take()
                    .filter(|retry| newer_than(&retry.version, &ready.release.version));
                progress.ready = Some(ready);
            }
        }
        progress.verifying_cache = false;
        publish(&progress.snapshot(&self.current));
        self.initialized.send_replace(true);
    }

    async fn wait_for_startup(&self) {
        self.initialized.subscribe()
            .wait_for(|done| *done)
            .await
            .expect("update state owns the sender");
    }

    fn progress_for(&self, generation: u64) -> Option<std::sync::MutexGuard<'_, UpdateProgress>> {
        let progress = self.progress.lock().unwrap();
        (progress.generation == generation).then_some(progress)
    }

    #[cfg(test)]
    fn load(current: Version, conn: &Connection, cache: UpdateCache) -> rusqlite::Result<Self> {
        let (state, startup) = Self::read_settings(current, conn, cache)?;
        let ready = state.verify_cache(&startup);
        state.finish_startup(startup, ready, |_| {});
        Ok(state)
    }

    pub fn available_version(&self) -> Option<(String, bool)> {
        let progress = self.progress.lock().unwrap();
        if progress.verifying_cache {
            return None;
        }
        progress.available(&self.current).map(|release| {
            let ready = progress
                .ready
                .as_ref()
                .is_some_and(|ready| ready.release.version == release.version);
            (release.version.to_string(), ready)
        })
    }
}

fn publish(app: &AppHandle, snapshot: &UpdateSnapshot) {
    schedule_changed(app);
    emit_status(app, snapshot);
}

pub fn schedule_changed(app: &AppHandle) {
    if let Some(state) = app.try_state::<UpdateState>() {
        state.schedule_changed.notify_one();
    }
}

fn emit_status(app: &AppHandle, snapshot: &UpdateSnapshot) {
    if let Err(error) = app.emit_to("main", STATUS_EVENT, snapshot) {
        crate::error!("Could not publish update status: {error}");
    }
}

fn start_download(app: &AppHandle, progress: &mut UpdateProgress, release: Release, manual: bool) {
    let state = app.state::<UpdateState>();
    let Some(asset) = &release.asset else { return };
    let Some(transfer) = progress.begin_download(release.clone(), manual, wall_clock_ms()) else {
        return;
    };
    let cache = state.cache.clone();
    let app = app.clone();
    let version = release.version.clone();
    let policy = download::Policy::production(asset.size);
    tauri::async_runtime::spawn(async move {
        let shared = transfer.clone();
        let task = tauri::async_runtime::spawn_blocking(move || {
            download::download(
                &cache,
                &release,
                manual,
                &shared,
                &policy,
                download::free_space,
            )
        });
        let mut bytes = 0;
        while !task.inner().is_finished() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let received = transfer.received.load(Ordering::Relaxed);
            if received != bytes && !transfer.cancelled.load(Ordering::Relaxed) {
                bytes = received;
                let state = app.state::<UpdateState>();
                let progress = state.progress.lock().unwrap();
                emit_status(&app, &progress.snapshot(&state.current));
            }
        }
        let result = task.await.unwrap_or(Err(Deferred::Failed));
        let state = app.state::<UpdateState>();
        {
            let mut progress = state.progress.lock().unwrap();
            let db = app.state::<DbState>();
            let queued = progress.finish_download(
                &state.cache,
                result,
                &db.conn.lock().unwrap(),
                wall_clock_ms(),
            );
            if let Some(next) = queued {
                start_download(&app, &mut progress, next, true);
            } else if let Some(next) = progress
                .eligible(&state.current)
                .filter(|next| newer_than(&next.version, &version))
                .cloned()
                .filter(|_| automatic_allowed(&app, &progress))
            {
                start_download(&app, &mut progress, next, false);
            }
            publish(&app, &progress.snapshot(&state.current));
        }
        crate::app::tray::refresh_tray(&app);
    });
}

fn automatic_allowed(app: &AppHandle, progress: &UpdateProgress) -> bool {
    !cfg!(debug_assertions)
        && progress.onboarding_done
        && progress
            .wake_until
            .is_none_or(|until| Instant::now() >= until)
        && app
            .state::<SettingsState>()
            .update_check_enabled
            .load(Ordering::Relaxed)
}

fn begin(app: &AppHandle, generation: u64, manual: bool) -> Option<CheckReceiver> {
    let state = app.state::<UpdateState>();
    let mut progress = state.progress_for(generation)?;
    if !manual && !automatic_allowed(app, &progress) {
        return None;
    }
    let (receiver, request) = progress.begin(manual, wall_clock_ms(), Instant::now())?;
    if let Some(request) = request {
        publish(app, &progress.snapshot(&state.current));
        tauri::async_runtime::spawn(run(app.clone(), request));
    }
    Some(receiver)
}

fn allow_manual_release(
    app: &AppHandle,
    progress: &mut UpdateProgress,
    release: &Release,
) -> AppResult<()> {
    if release.asset.is_some()
        && progress
            .skipped
            .as_ref()
            .is_some_and(|skipped| !newer_than(&release.version, skipped))
    {
        app.state::<DbState>()
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM settings WHERE key = ?", [SKIPPED_KEY])?;
        progress.skipped = None;
        progress.dismissed = None;
    }
    Ok(())
}

async fn run(app: AppHandle, request: Request) {
    let Request {
        etag,
        generation,
        result,
    } = request;
    let response =
        tauri::async_runtime::spawn_blocking(move || http::fetch(http::ENDPOINT, etag.as_deref()))
            .await;
    let now = wall_clock_ms();
    let checked = match response {
        Ok(response) => response.interpret(http::RELEASES, now),
        Err(_) => Err(Failure::new(
            CheckError::Failed,
            "native request worker failed",
        )),
    };
    let state = app.state::<UpdateState>();
    {
        let mut progress = state.progress.lock().unwrap();
        if generation == progress.generation {
            let db = app.state::<DbState>();
            let successful = checked.is_ok();
            progress.finish(checked, now, &mut db.conn.lock().unwrap());
            progress.in_flight = None;
            let manual = std::mem::take(&mut progress.manual_check_requested);
            progress.invalidate_ready(&state.cache);
            if manual {
                if successful && progress.failure.is_none() && !progress.download_blocked {
                    if let Some(release) =
                        progress.latest(&state.current).cloned().filter(|release| {
                            allow_manual_release(&app, &mut progress, release).is_ok()
                        })
                    {
                        start_download(&app, &mut progress, release, manual);
                    }
                }
            } else if automatic_allowed(&app, &progress) {
                if let Some(release) = progress.scheduled_download(&state.current, now) {
                    start_download(&app, &mut progress, release, false);
                }
            }
        }
        let snapshot = progress.snapshot(&state.current);
        publish(&app, &snapshot);
        result.send_replace(Some(snapshot));
    }
    crate::app::tray::refresh_tray(&app);
}

fn poll_updates(app: &AppHandle) {
    let generation = app.state::<UpdateState>().progress.lock().unwrap().generation;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<UpdateState>().wait_for_startup().await;
        poll_generation(&app, generation);
    });
}

fn poll_generation(app: &AppHandle, generation: u64) {
    if begin(app, generation, false).is_some() {
        return;
    }
    let state = app.state::<UpdateState>();
    let Some(mut progress) = state.progress_for(generation) else { return };
    let invalidated = progress.invalidate_ready(&state.cache);
    let next = automatic_allowed(app, &progress)
        .then(|| progress.scheduled_download(&state.current, wall_clock_ms()))
        .flatten();
    let starting = next.is_some();
    if let Some(release) = next {
        start_download(app, &mut progress, release, false);
    }
    if invalidated || starting {
        publish(app, &progress.snapshot(&state.current));
        drop(progress);
        crate::app::tray::refresh_tray(app);
    }
}

pub fn start_scheduler(app: AppHandle, first_open: bool) {
    if cfg!(debug_assertions) { return; }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(if first_open { 80 } else { 20 })).await;
        let state = app.state::<UpdateState>();
        state.wait_for_startup().await;
        loop {
            let (generation, delay) = {
                let mut progress = state.progress.lock().unwrap();
                let enabled = app.state::<SettingsState>().update_check_enabled.load(Ordering::Relaxed);
                let delay = if enabled {
                    progress.next_poll(&state.current, wall_clock_ms(), Instant::now())
                } else {
                    None
                };
                (progress.generation, delay)
            };
            match delay {
                Some(delay) if delay.is_zero() => poll_generation(&app, generation),
                Some(delay) => { let _ = tokio::time::timeout(delay, state.schedule_changed.notified()).await; }
                None => state.schedule_changed.notified().await,
            }
        }
    });
}

pub(crate) fn verify_on_startup(app: AppHandle, startup: StartupVerification, clean_mounts: bool) {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<UpdateState>();
        if clean_mounts {
            install::cleanup_mounts();
        }
        let ready = state.verify_cache(&startup);
        state.finish_startup(startup, ready, |snapshot| publish(&app, snapshot));
        crate::app::tray::refresh_tray(&app);
    });
}

pub fn set_enabled(app: &AppHandle, enabled: bool) -> AppResult<()> {
    let cleanup = {
        let state = app.state::<UpdateState>();
        let mut progress = state.progress.lock().unwrap();
        let db = app.state::<DbState>();
        let setting = &app.state::<SettingsState>().update_check_enabled;
        if enabled {
            db.settings_repo.set(ENABLED_KEY, "true")?;
            setting.store(true, Ordering::Relaxed);
            Ok(())
        } else {
            let disabled = progress.disable(&mut db.conn.lock().unwrap(), &state.cache);
            if disabled.is_ok() || matches!(disabled, Err(AppError::IO(_))) {
                setting.store(false, Ordering::Relaxed);
            }
            publish(app, &progress.snapshot(&state.current));
            disabled
        }
    };
    if enabled {
        schedule_changed(app);
        poll_updates(app);
    } else {
        crate::app::tray::refresh_tray(app);
    }
    cleanup?;
    Ok(())
}

pub fn set_onboarding_done(app: &AppHandle, value: &str) -> AppResult<()> {
    let state = app.state::<UpdateState>();
    let mut progress = state.progress.lock().unwrap();
    progress.save_onboarding_done(&app.state::<DbState>().settings_repo, value)?;
    state.schedule_changed.notify_one();
    Ok(())
}

pub fn check_after_wake(app: AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    let Some(state) = app.try_state::<UpdateState>() else {
        return;
    };
    state.progress.lock().unwrap().wake_until = Some(Instant::now() + WAKE_DELAY);
    state.schedule_changed.notify_one();
}

pub fn reset_settings(app: &AppHandle) -> AppResult<()> {
    let state = app.state::<UpdateState>();
    let mut progress = state.progress.lock().unwrap();
    let db = app.state::<DbState>();
    let mut conn = db.conn.lock().unwrap();
    let reset = progress.reset(&mut conn, &state.cache);
    publish(app, &progress.snapshot(&state.current));
    reset
}

#[tauri::command]
pub fn get_update_state(app: AppHandle, state: State<'_, UpdateState>) -> UpdateSnapshot {
    let mut progress = state.progress.lock().unwrap();
    let invalidated = progress.invalidate_ready(&state.cache);
    let snapshot = progress.snapshot(&state.current);
    if invalidated {
        publish(&app, &snapshot);
        drop(progress);
        crate::app::tray::refresh_tray(&app);
    }
    snapshot
}

#[tauri::command]
pub async fn check_for_updates_now(app: AppHandle) -> AppResult<UpdateSnapshot> {
    let state = app.state::<UpdateState>();
    let generation = state.progress.lock().unwrap().generation;
    state.wait_for_startup().await;
    let mut receiver = begin(&app, generation, true).ok_or_else(|| AppError::Validation("update_failed".into()))?;
    let completed = receiver
        .wait_for(Option::is_some)
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(completed.as_ref().expect("completed request").clone())
}

#[tauri::command]
pub async fn skip_update_version(app: AppHandle, version: Version) -> AppResult<UpdateSnapshot> {
    let state = app.state::<UpdateState>();
    let (generation, wait_for_manifest) = {
        let progress = state.progress.lock().unwrap();
        let known = progress.latest(&state.current).is_some_and(|release| release.version == version);
        (progress.generation, progress.verifying_cache && !known)
    };
    if wait_for_manifest {
        state.wait_for_startup().await;
    }
    let (snapshot, cleanup) = {
        let mut progress = state.progress_for(generation)
            .ok_or_else(|| AppError::Validation("update_failed".into()))?;
        if !progress
            .latest(&state.current)
            .is_some_and(|release| release.version == version)
            && !progress
                .ready
                .as_ref()
                .is_some_and(|ready| ready.release.version == version)
        {
            return Err(AppError::Validation("update_failed".into()));
        }
        let db = app.state::<DbState>();
        let mut conn = db.conn.lock().unwrap();
        let cleanup = skip(&mut progress, &mut conn, &state.cache, version);
        let snapshot = progress.snapshot(&state.current);
        publish(&app, &snapshot);
        (snapshot, cleanup)
    };
    crate::app::tray::refresh_tray(&app);
    cleanup?;
    Ok(snapshot)
}

fn skip(
    progress: &mut UpdateProgress,
    conn: &mut Connection,
    cache: &UpdateCache,
    version: Version,
) -> AppResult<()> {
    let tx = conn.transaction()?;
    let skipped = progress
        .skipped
        .as_ref()
        .filter(|previous| newer_than(previous, &version))
        .unwrap_or(&version)
        .clone();
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
        params![SKIPPED_KEY, skipped.to_string()],
    )?;
    tx.execute(
        "DELETE FROM settings WHERE key IN (?, ?, ?)",
        [
            INSTALL_ATTEMPT_KEY,
            INSTALL_REMINDED_KEY,
            DOWNLOAD_RETRY_KEY,
        ],
    )?;
    tx.commit()?;
    progress.skipped = Some(skipped);
    progress.clear_downloads(cache)?;
    Ok(())
}

#[tauri::command]
pub fn dismiss_update_banner(app: AppHandle, version: Version) -> UpdateSnapshot {
    let state = app.state::<UpdateState>();
    let mut progress = state.progress.lock().unwrap();
    if progress
        .latest(&state.current)
        .is_some_and(|release| release.version == version)
        || progress
            .ready
            .as_ref()
            .is_some_and(|ready| ready.release.version == version)
    {
        progress.dismissed = Some(version);
    }
    let snapshot = progress.snapshot(&state.current);
    publish(&app, &snapshot);
    snapshot
}

#[tauri::command(async)]
pub fn take_incomplete_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> AppResult<Option<Release>> {
    let mut progress = state.progress.lock().unwrap();
    let invalidated = progress.invalidate_ready(&state.cache);
    let release = if progress.incomplete_install {
        let db = app.state::<DbState>();
        let conn = db.conn.lock().unwrap();
        progress.take_incomplete_install(&conn)?
    } else {
        None
    };
    if invalidated || release.is_some() {
        publish(&app, &progress.snapshot(&state.current));
        drop(progress);
        crate::app::tray::refresh_tray(&app);
    }
    Ok(release)
}

#[tauri::command]
pub async fn download_update_now(app: AppHandle, version: Version) -> AppResult<UpdateSnapshot> {
    let state = app.state::<UpdateState>();
    let generation = state.progress.lock().unwrap().generation;
    state.wait_for_startup().await;
    let snapshot = {
        let mut progress = state.progress_for(generation)
            .ok_or_else(|| AppError::Validation("update_failed".into()))?;
        if progress.download_blocked {
            return Err(AppError::Validation("update_failed".into()));
        }
        progress.invalidate_ready(&state.cache);
        let release = progress
            .latest(&state.current)
            .filter(|release| release.version == version && release.asset.is_some())
            .cloned()
            .ok_or_else(|| AppError::Validation("update_failed".into()))?;
        allow_manual_release(&app, &mut progress, &release)?;
        start_download(&app, &mut progress, release, true);
        let snapshot = progress.snapshot(&state.current);
        publish(&app, &snapshot);
        snapshot
    };
    crate::app::tray::refresh_tray(&app);
    Ok(snapshot)
}

async fn prepare_install(
    app: &AppHandle,
    version: &Version,
    installing: bool,
) -> Result<(install::PreparedInstall, u64), InstallError> {
    let state = app.state::<UpdateState>();
    let (release, generation) = {
        let mut progress = state.progress.lock().unwrap();
        if progress.verifying_cache {
            return Err(InstallError::Missing);
        }
        let Some(release) = progress
            .ready
            .as_ref()
            .filter(|ready| &ready.release.version == version)
            .map(|ready| ready.release.clone())
        else {
            if installing {
                if let Some(release) = progress
                    .eligible(&state.current)
                    .filter(|release| &release.version == version)
                    .cloned()
                {
                    start_download(app, &mut progress, release, true);
                    publish(app, &progress.snapshot(&state.current));
                }
            }
            return Err(InstallError::Missing);
        };
        if progress.installing {
            return Err(InstallError::Failed);
        }
        if installing {
            progress.installing = true;
            if let Some(active) = &progress.active_download {
                active.transfer.cancel();
            }
        }
        (release, progress.generation)
    };
    let cache = state.cache.clone();
    let candidate = release.clone();
    let result = tauri::async_runtime::spawn_blocking(move || install::prepare(&cache, &candidate))
        .await
        .unwrap_or(Err(InstallError::Failed));
    let result = {
        let mut progress = state.progress.lock().unwrap();
        let current = progress.generation == generation
            && progress
                .ready
                .as_ref()
                .is_some_and(|ready| &ready.release.version == version);
        let result = if current {
            result
        } else {
            Err(InstallError::Missing)
        };
        if result.is_err() && installing {
            progress.installing = false;
        }
        if current && matches!(result, Err(InstallError::Missing | InstallError::Invalid)) {
            progress.remove_ready(&state.cache);
            if installing {
                start_download(app, &mut progress, release, true);
            }
            publish(app, &progress.snapshot(&state.current));
        } else if result.is_err() && installing {
            if let Some(next) = progress.queued_download.take() {
                start_download(app, &mut progress, next, true);
                publish(app, &progress.snapshot(&state.current));
            }
        }
        result
    };
    if result.is_err() {
        crate::app::tray::refresh_tray(app);
    }
    result.map(|prepared| (prepared, generation))
}

#[tauri::command]
pub async fn inspect_update(
    app: AppHandle,
    version: Version,
) -> Result<InstallPreview, InstallError> {
    let (prepared, _) = prepare_install(&app, &version, false).await?;
    tauri::async_runtime::spawn_blocking(move || prepared.preview())
        .await
        .map_err(|_| InstallError::Failed)
}

fn record_install_attempt(conn: &mut Connection, version: &Version) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
        params![INSTALL_ATTEMPT_KEY, version.to_string()],
    )?;
    tx.execute("DELETE FROM settings WHERE key = ?", [INSTALL_REMINDED_KEY])?;
    tx.commit()
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    version: Version,
    confirmed_automatic: Option<bool>,
) -> Result<Option<InstallPreview>, InstallError> {
    let (prepared, generation) = prepare_install(&app, &version, true).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<UpdateState>();
        let mut progress = state.progress.lock().unwrap();
        let preview = prepared.preview();
        let result = if progress.generation != generation
            || !progress
                .ready
                .as_ref()
                .is_some_and(|ready| ready.release.version == version)
        {
            Err(InstallError::Missing)
        } else if confirmed_automatic != Some(preview.automatic) {
            Ok(Some(preview))
        } else {
            let db = app.state::<DbState>();
            let marked = record_install_attempt(&mut db.conn.lock().unwrap(), &version);
            marked
                .map_err(|_| InstallError::Failed)
                .and_then(|()| prepared.launch())
                .map(|()| None)
        };
        if matches!(result, Ok(None)) {
            crate::app::system::request_app_exit(&app);
        } else {
            progress.installing = false;
            if let Some(next) = progress.queued_download.take() {
                start_download(&app, &mut progress, next, true);
                publish(&app, &progress.snapshot(&state.current));
            }
        }
        result
    })
    .await
    .map_err(|_| InstallError::Failed)?
}

#[cfg(test)]
mod tests;
