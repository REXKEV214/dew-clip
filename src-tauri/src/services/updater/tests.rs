use super::*;
use cache::TestDirectory;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;

fn settings_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);")
        .unwrap();
    conn
}

fn release(version: &str) -> Release {
    Release {
        version: Version::parse(version).unwrap(),
        release_url: format!("{}tag/v{version}", http::RELEASES),
        notes_preview: "Release notes".into(),
        asset: None,
    }
}

fn downloadable_release(version: &str, bytes: &[u8]) -> Release {
    let mut release = release(version);
    release.asset = Some(ReleaseAsset {
        size: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(bytes)),
        download_url: format!(
            "{}v{version}/{}",
            http::DOWNLOADS,
            http::dmg_name(&release.version)
        ),
    });
    release
}

fn stage(cache: &UpdateCache, release: &Release, bytes: &[u8]) -> cache::Part {
    cache.ensure_dir().unwrap();
    let mut part = cache.temporary(&http::dmg_name(&release.version)).unwrap();
    part.file.write_all(bytes).unwrap();
    part.file.sync_all().unwrap();
    part
}

fn load(dirs: &TestDirectory, version: &str, conn: &Connection) -> UpdateState {
    UpdateState::load(Version::parse(version).unwrap(), conn, dirs.updates()).unwrap()
}

#[test]
fn cached_release_from_before_asset_support_still_loads() {
    let conn = settings_db();
    conn.execute("INSERT INTO settings VALUES (?, ?)", params![RELEASE_KEY,
        r#"{"version":"1.2.0","releaseUrl":"https://github.com/REXKEV214/dew-clip/releases/tag/v1.2.0","notesPreview":"Release notes"}"#,
    ]).unwrap();
    let cached = CachedCheck::load(&conn).unwrap().release.unwrap();
    assert_eq!(cached.version, Version::new(1, 2, 0));
    assert!(cached.asset.is_none());
}

#[test]
fn startup_verification_keeps_install_and_transfers_idle_until_the_final_snapshot() {
    use std::future::Future;
    use std::task::{Context, Waker};

    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let bytes = b"cached update";
    let release = downloadable_release("1.2.0", bytes);
    cache.commit(release.clone(), stage(&cache, &release, bytes)).unwrap();
    let mut conn = settings_db();
    record_install_attempt(&mut conn, &release.version).unwrap();
    let db = Mutex::new(conn);
    let (state, startup) = UpdateState::read_settings(Version::new(1, 1, 0), &db.lock().unwrap(), cache).unwrap();
    let mut waiting = std::pin::pin!(state.wait_for_startup());
    let mut context = Context::from_waker(Waker::noop());
    assert!(waiting.as_mut().poll(&mut context).is_pending());
    {
        let mut progress = state.progress.lock().unwrap();
        let snapshot = progress.snapshot(&state.current);
        assert_eq!(snapshot.status, Status::Idle);
        assert!(snapshot.ready.is_none() && !snapshot.available && !snapshot.incomplete_install);
        assert!(progress.begin(true, 0, Instant::now()).is_none());
        assert!(progress.begin_download(release.clone(), true, 0).is_none());
    }
    let conn = db.lock().unwrap();
    let ready = std::thread::scope(|scope| scope.spawn(|| state.verify_cache(&startup)).join().unwrap());
    assert!(ready.is_some());
    assert!(state.available_version().is_none());
    state.finish_startup(startup, ready, |snapshot| {
        assert_eq!(snapshot.ready.as_ref().unwrap().version, release.version);
        assert!(snapshot.incomplete_install);
        assert!(waiting.as_mut().poll(&mut context).is_pending());
    });
    assert!(waiting.as_mut().poll(&mut context).is_ready());
    let mut progress = state.progress.lock().unwrap();
    assert!(progress.take_incomplete_install(&conn).unwrap().is_some());
    assert!(progress.take_incomplete_install(&conn).unwrap().is_none());
    assert!(progress.begin(true, 0, Instant::now()).is_some());
}

#[test]
fn skip_disable_and_reset_supersede_an_unpublished_cache_verification() {
    for action in ["skip", "disable", "reset"] {
        let dirs = TestDirectory::new();
        let cache = dirs.updates();
        let bytes = b"previously verified download";
        let release = downloadable_release("1.2.0", bytes);
        cache.commit(release.clone(), stage(&cache, &release, bytes)).unwrap();
        let mut conn = settings_db();
        record_install_attempt(&mut conn, &release.version).unwrap();
        let (state, startup) = UpdateState::read_settings(Version::new(1, 1, 0), &conn, cache).unwrap();
        let verified = state.verify_cache(&startup);
        assert!(verified.is_some());
        let waiting_request = state.progress.lock().unwrap().generation;
        {
            let mut progress = state.progress.lock().unwrap();
            match action {
                "skip" => skip(&mut progress, &mut conn, &state.cache, release.version.clone()).unwrap(),
                "disable" => progress.disable(&mut conn, &state.cache).unwrap(),
                _ => progress.reset(&mut conn, &state.cache).unwrap(),
            }
            assert_ne!(progress.generation, startup.generation);
            assert!(progress.verifying_cache);
        }
        state.finish_startup(startup, verified, |snapshot| {
            assert!(!snapshot.available && !snapshot.incomplete_install);
            assert!(snapshot.ready.is_none());
            assert_eq!(snapshot.skipped_version.is_some(), action == "skip");
        });
        assert!(state.progress_for(waiting_request).is_none());
        assert!(!state.cache.path(&release.version).exists());
    }
}

#[test]
fn verified_download_reappears_after_later_and_an_incomplete_install_prompts_once() {
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let mut conn = settings_db();
    let state = load(&dirs, "1.1.0", &conn);
    let bytes = b"downloaded image";
    let release = downloadable_release("1.2.0", bytes);
    let mut progress = state.progress.lock().unwrap();
    progress.cache.release = Some(release.clone());
    assert!(progress.begin_download(release.clone(), false, 0).is_some());
    assert!(!progress.snapshot(&state.current).available);
    progress.finish_download(&cache, Ok(stage(&cache, &release, bytes)), &conn, 0);
    assert!(progress.snapshot(&state.current).available);
    assert!(progress.ready.is_some());
    progress.dismissed = Some(release.version.clone());
    assert!(progress.snapshot(&state.current).banner_dismissed);
    drop(progress);
    let state = load(&dirs, "1.1.0", &conn);
    let snapshot = state.progress.lock().unwrap().snapshot(&state.current);
    assert!(snapshot.ready.is_some());
    assert!(!snapshot.banner_dismissed);
    assert!(!snapshot.incomplete_install);

    record_install_attempt(&mut conn, &release.version).unwrap();
    let state = load(&dirs, "1.1.0", &conn);
    let mut progress = state.progress.lock().unwrap();
    assert!(progress.snapshot(&state.current).incomplete_install);
    assert_eq!(
        progress
            .take_incomplete_install(&conn)
            .unwrap()
            .unwrap()
            .version,
        release.version
    );
    assert!(progress.take_incomplete_install(&conn).unwrap().is_none());
    drop(progress);
    let state = load(&dirs, "1.1.0", &conn);
    let mut progress = state.progress.lock().unwrap();
    let snapshot = progress.snapshot(&state.current);
    assert!(snapshot.available);
    assert!(snapshot.ready.is_some());
    assert!(!snapshot.banner_dismissed);
    assert!(!snapshot.incomplete_install);
    assert!(progress.take_incomplete_install(&conn).unwrap().is_none());
    drop(progress);
    record_install_attempt(&mut conn, &release.version).unwrap();
    let state = load(&dirs, "1.1.0", &conn);
    assert!(state
        .progress
        .lock()
        .unwrap()
        .take_incomplete_install(&conn)
        .unwrap()
        .is_some());

    fs::write(cache.root.join(".DewClip_1.3.0.dmg.abandoned.part"), [0]).unwrap();
    fs::write(cache.root.join("DewClip_1.3.0.dmg"), [0]).unwrap();
    let state = load(&dirs, "1.2.0", &conn);
    assert!(state.progress.lock().unwrap().ready.is_none());
    assert_eq!(fs::read_dir(&cache.root).unwrap().count(), 0);
    for key in [INSTALL_ATTEMPT_KEY, INSTALL_REMINDED_KEY] {
        assert!(SqliteSettingsRepository::get_raw(&conn, key)
            .unwrap()
            .is_none());
    }
}

#[test]
fn a_missing_changed_or_symlinked_dmg_is_no_longer_ready() {
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let conn = settings_db();
    let release = downloadable_release("1.2.0", b"image");
    let path = cache.path(&release.version);
    let save = || {
        cache
            .commit(release.clone(), stage(&cache, &release, b"image"))
            .unwrap()
    };

    save();
    fs::remove_file(&path).unwrap();
    let state = load(&dirs, "1.1.0", &conn);
    assert!(state.progress.lock().unwrap().ready.is_none());
    save();
    let state = load(&dirs, "1.1.0", &conn);
    fs::write(&path, b"other").unwrap();
    #[cfg(target_os = "macos")]
    assert!(matches!(
        cache.copy_verified_snapshot(&release, &dirs.0.join("snapshot.dmg")),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData
    ));
    #[cfg(not(target_os = "macos"))]
    assert!(matches!(
        install::prepare(&cache, &release),
        Err(InstallError::Invalid)
    ));
    let mut progress = state.progress.lock().unwrap();
    assert!(progress.invalidate_ready(&cache));
    assert!(progress.ready.is_none());
    assert!(!path.exists());

    #[cfg(unix)]
    {
        save();
        fs::remove_file(&path).unwrap();
        let outside = dirs.0.join("outside");
        fs::write(&outside, b"image").unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        let state = load(&dirs, "1.1.0", &conn);
        assert!(state.progress.lock().unwrap().ready.is_none());
        assert_eq!(fs::read(&outside).unwrap(), b"image");
        assert!(!path.exists());
    }
}

#[test]
fn a_failed_newer_download_preserves_the_ready_dmg_until_a_verified_replacement() {
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let conn = settings_db();
    let older = downloadable_release("1.2.0", b"old image");
    let newer = downloadable_release("1.3.0", b"new image");
    cache
        .commit(older.clone(), stage(&cache, &older, b"old image"))
        .unwrap();
    let current = load(&dirs, "1.1.0", &conn);
    let mut progress = current.progress.lock().unwrap();
    progress.cache.release = Some(newer.clone());
    assert!(progress.begin_download(newer.clone(), false, 0).is_some());
    assert!(progress.begin_download(newer.clone(), false, 0).is_none());
    assert_eq!(
        progress.available(&current.current).unwrap().version,
        older.version
    );
    progress.finish_download(&cache, Err(Deferred::Failed), &conn, 0);
    assert_eq!(
        progress.available(&current.current).unwrap().version,
        newer.version
    );
    assert_eq!(
        progress.ready.as_ref().unwrap().release.version,
        older.version
    );
    assert!(cache.path(&older.version).exists());
    assert!(!cache.path(&newer.version).exists());
    assert!(progress.begin_download(newer.clone(), false, 0).is_none());
    assert!(progress.begin_download(newer.clone(), true, 0).is_some());
    progress.finish_download(&cache, Ok(stage(&cache, &newer, b"new image")), &conn, 0);
    assert!(!cache.path(&older.version).exists());
    assert_eq!(
        progress.ready.as_ref().unwrap().release.version,
        newer.version
    );
    assert_eq!(fs::read(cache.path(&newer.version)).unwrap(), b"new image");
}

#[test]
fn skip_disable_and_reset_cancel_transfers_clear_cache_and_reject_stale_results() {
    for action in [
        skip as fn(&mut UpdateProgress, &mut Connection, &UpdateCache, Version) -> _,
        |progress, conn, cache, _| progress.disable(conn, cache),
        |progress, conn, cache, _| progress.reset(conn, cache),
    ] {
        let dirs = TestDirectory::new();
        let cache = dirs.updates();
        let mut conn = settings_db();
        let older = downloadable_release("1.2.0", b"old image");
        let newer = downloadable_release("1.3.0", b"new image");
        cache
            .commit(older.clone(), stage(&cache, &older, b"old image"))
            .unwrap();
        let state = load(&dirs, "1.1.0", &conn);
        let mut progress = state.progress.lock().unwrap();
        let transfer = progress.begin_download(newer.clone(), false, 0).unwrap();
        progress.deferred = Some(DownloadDeferral {
            version: newer.version.clone(),
            reason: Deferred::Slow,
            retry_at_ms: 0,
        });
        progress.save_download_retry(&conn).unwrap();
        let stale = stage(&cache, &newer, b"new image");
        let clipboard = cache.root.join("clipboard.db");
        Connection::open(&clipboard)
            .unwrap()
            .execute_batch("CREATE TABLE clipboard (content TEXT);")
            .unwrap();
        let attachment = cache.root.join("attachments/photo.png");
        fs::create_dir(attachment.parent().unwrap()).unwrap();
        fs::write(&attachment, b"photo").unwrap();
        let unrelated_dmg = cache.root.join("export.dmg");
        fs::write(&unrelated_dmg, b"export").unwrap();
        let unrelated_part = cache.root.join("document.part");
        fs::write(&unrelated_part, b"document").unwrap();
        let directory_named_like_dmg = cache.root.join("DewClip_1.4.0.dmg");
        fs::create_dir(&directory_named_like_dmg).unwrap();
        fs::write(directory_named_like_dmg.join("keep"), b"keep").unwrap();
        let generation = progress.generation;
        action(&mut progress, &mut conn, &cache, older.version).unwrap();
        assert_ne!(generation, progress.generation);
        assert!(transfer.cancelled.load(Ordering::Relaxed));
        assert!(progress.ready.is_none());
        assert_eq!(fs::read_dir(&cache.root).unwrap().count(), 5);
        progress.finish_download(&cache, Ok(stale), &conn, 0);
        assert!(progress.ready.is_none());
        assert_eq!(fs::read_dir(&cache.root).unwrap().count(), 5);
        assert_eq!(fs::read(&attachment).unwrap(), b"photo");
        assert_eq!(
            fs::read(directory_named_like_dmg.join("keep")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read(unrelated_dmg).unwrap(), b"export");
        assert_eq!(fs::read(unrelated_part).unwrap(), b"document");
        assert_eq!(
            Connection::open(clipboard)
                .unwrap()
                .query_row("SELECT count(*) FROM clipboard", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(SqliteSettingsRepository::get_raw(&conn, DOWNLOAD_RETRY_KEY)
            .unwrap()
            .is_none());
    }
}

#[test]
fn cache_overlap_blocks_download_and_cleanup_at_startup_and_after_migration() {
    let dirs = TestDirectory::new();
    let source = dirs.0.join("data");
    let mut cache = dirs.updates();
    fs::create_dir(&source).unwrap();
    fs::create_dir(&cache.root).unwrap();
    let source_db = Connection::open(source.join("clipboard.db")).unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&source_db).unwrap();
    fs::create_dir(source.join("attachments")).unwrap();
    fs::write(source.join("attachments/photo.png"), b"photo").unwrap();
    let release = downloadable_release("1.2.0", b"download");
    CachedCheck {
        checked_at: Some(1),
        release: Some(release.clone()),
        etag: None,
    }
    .save(&mut Connection::open(source.join("clipboard.db")).unwrap())
    .unwrap();
    drop(source_db);
    cache.exclude_data_dir(&source);
    assert!(cache.usable);
    crate::app::data_directory::request_move(&source, &source, &cache.root).unwrap();
    let moved = crate::app::data_directory::apply_requested_move(&source, &source)
        .unwrap()
        .unwrap();
    cache.exclude_data_dir(&moved);
    assert!(!cache.usable);

    let mut fresh_cache = dirs.updates();
    fresh_cache.exclude_data_dir(&moved);
    assert!(!fresh_cache.usable);
    let mut containing_cache = dirs.updates();
    containing_cache.exclude_data_dir(&moved.join("attachments"));
    assert!(!containing_cache.usable);
    let mut nested_cache = UpdateCache::new(moved.join("unused-directory/updates"));
    nested_cache.exclude_data_dir(&moved);
    assert!(!nested_cache.usable);

    let conn = Connection::open(moved.join("clipboard.db")).unwrap();
    for cache in [cache, fresh_cache] {
        // 即使数据目录里有同名文件，也不能作为更新文件处理。
        fs::write(cache.path(&release.version), b"user file").unwrap();
        let state = UpdateState::load(Version::new(1, 1, 0), &conn, cache.clone()).unwrap();
        let mut progress = state.progress.lock().unwrap();
        assert!(progress.scheduled_download(&state.current, 1).is_none());
        assert!(progress.begin_download(release.clone(), true, 1).is_none());
        assert!(progress
            .snapshot(&state.current)
            .latest
            .unwrap()
            .asset
            .is_none());
        progress.clear_downloads(&cache).unwrap();
        assert_eq!(
            fs::read(cache.path(&release.version)).unwrap(),
            b"user file"
        );
        assert_eq!(
            fs::read(moved.join("attachments/photo.png")).unwrap(),
            b"photo"
        );
    }
}

#[test]
fn interrupted_download_and_persisted_backoff_resume_independently_of_daily_checks() {
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let mut conn = settings_db();
    let release = downloadable_release("1.2.0", b"image");
    let checked_at = 100_000_000;
    CachedCheck {
        checked_at: Some(checked_at),
        release: Some(release.clone()),
        etag: None,
    }
    .save(&mut conn)
    .unwrap();
    cache.ensure_dir().unwrap();
    fs::write(
        cache.root.join(".DewClip_1.2.0.dmg.abandoned.part"),
        b"partial",
    )
    .unwrap();
    let state = load(&dirs, "1.1.0", &conn);
    let mut progress = state.progress.lock().unwrap();
    assert_eq!(fs::read_dir(&cache.root).unwrap().count(), 0);
    assert!(!progress.cache.due(checked_at + 1));
    assert_eq!(
        progress
            .scheduled_download(&state.current, checked_at + 1)
            .unwrap()
            .version,
        release.version
    );
    assert!(progress
        .begin_download(release.clone(), false, checked_at + 1)
        .is_some());
    let failed_at = checked_at + 20;
    progress.finish_download(&cache, Err(Deferred::Slow), &conn, failed_at);
    drop(progress);

    let state = load(&dirs, "1.1.0", &conn);
    let mut progress = state.progress.lock().unwrap();
    let retry_at = failed_at + FAILURE_BACKOFF.as_millis() as i64;
    assert!(matches!(
        progress.download_status(),
        Some(DownloadStatus::Deferred {
            reason: Deferred::Slow,
            ..
        })
    ));
    assert!(progress
        .scheduled_download(&state.current, retry_at - 1)
        .is_none());
    assert_eq!(
        progress
            .scheduled_download(&state.current, retry_at)
            .unwrap()
            .version,
        release.version
    );
    assert!(progress
        .begin_download(release.clone(), true, retry_at - 1)
        .is_some());
    progress.finish_download(
        &cache,
        Ok(stage(&cache, &release, b"image")),
        &conn,
        retry_at,
    );
    assert!(SqliteSettingsRepository::get_raw(&conn, DOWNLOAD_RETRY_KEY)
        .unwrap()
        .is_none());
    let state = load(&dirs, "1.1.0", &conn);
    assert!(state
        .progress
        .lock()
        .unwrap()
        .scheduled_download(&state.current, retry_at)
        .is_none());
}

#[test]
fn low_space_defers_without_opening_a_part_file() {
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let bytes = b"image";
    let release = downloadable_release("1.2.0", bytes);
    let policy = download::Policy::production(bytes.len() as u64);
    let result = download::download(
        &cache,
        &release,
        false,
        &Transfer::default(),
        &policy,
        |_| Ok(200 * 1024 * 1024 - 1),
    );
    assert!(matches!(result, Err(Deferred::Space)));
    assert_eq!(fs::read_dir(&cache.root).unwrap().count(), 0);
}

#[test]
fn automatic_checks_wait_until_due_and_until_the_network_has_had_time_after_wake() {
    let checked_at = 100_000_000;
    let now = Instant::now();
    let mut progress = UpdateProgress {
        onboarding_done: true,
        cache: CachedCheck {
            checked_at: Some(checked_at),
            ..Default::default()
        },
        ..Default::default()
    };
    let due = checked_at + CHECK_INTERVAL_MS;
    let version = Version::new(1, 0, 0);
    assert_eq!(progress.next_poll(&version, checked_at, now), Some(Duration::from_millis(CHECK_INTERVAL_MS as u64)));
    assert_eq!(progress.next_poll(&version, due - 1, now), Some(Duration::from_millis(1)));
    assert_eq!(progress.next_poll(&version, checked_at - 1, now), Some(Duration::ZERO));
    assert!(progress.cache.due(checked_at - 1));
    assert!(progress.begin(false, due - 1, now).is_none());
    progress.wake_until = Some(now + WAKE_DELAY);
    assert_eq!(progress.next_poll(&version, due, now), Some(WAKE_DELAY));
    assert!(progress.begin(false, due, now).is_none());
    assert!(progress.begin(false, due, now + WAKE_DELAY).is_some());
}

#[test]
fn failure_backoff_counts_wall_clock_time_even_when_monotonic_time_stands_still() {
    let mut conn = settings_db();
    let mut progress = UpdateProgress {
        onboarding_done: true,
        ..Default::default()
    };
    let now = Instant::now();
    let failed_at = 100_000_000;
    progress.finish(
        Err(Failure::new(CheckError::Offline, "offline")),
        failed_at,
        &mut conn,
    );
    let due = failed_at + FAILURE_BACKOFF.as_millis() as i64;
    assert!(progress.begin(false, due - 1, now).is_none());
    assert!(progress.begin(false, due, now).is_some());
}

#[test]
fn rate_limit_backoff_starts_fresh_when_the_clock_moves_backwards() {
    let mut conn = settings_db();
    let mut progress = UpdateProgress {
        onboarding_done: true,
        ..Default::default()
    };
    let now = Instant::now();
    let failed_at = 100_000_000;
    let retry_after = FAILURE_BACKOFF * 2;
    progress.finish(
        Err(Failure {
            kind: CheckError::RateLimited,
            retry_after: Some(retry_after),
            detail: "GitHub rate limit",
        }),
        failed_at,
        &mut conn,
    );
    let rolled_back = failed_at - CHECK_INTERVAL_MS;
    assert_eq!(progress.next_poll(&Version::new(1, 0, 0), rolled_back, now), Some(retry_after));
    assert!(progress.begin(false, rolled_back, now).is_none());
    let due = rolled_back + retry_after.as_millis() as i64;
    assert!(progress.begin(false, due - 1, now).is_none());
    assert!(progress.begin(false, due, now).is_some());
}

#[test]
fn deferred_download_wakes_before_the_next_daily_check() {
    let mut progress = UpdateProgress { onboarding_done: true, ..Default::default() };
    let current = Version::new(1, 0, 0);
    let release = downloadable_release("2.0.0", b"package");
    progress.deferred = Some(DownloadDeferral {
        version: release.version.clone(), reason: Deferred::Failed, retry_at_ms: 2500,
    });
    progress.cache.checked_at = Some(1000);
    progress.cache.release = Some(release);
    assert_eq!(progress.next_poll(&current, 1000, Instant::now()), Some(Duration::from_millis(1500)));
    progress.onboarding_done = false;
    assert_eq!(progress.next_poll(&current, 1000, Instant::now()), None);
}

#[test]
fn automatic_checks_use_in_memory_onboarding_state_until_settings_change() {
    let dirs = TestDirectory::new();
    let conn = std::sync::Arc::new(Mutex::new(settings_db()));
    let settings = SqliteSettingsRepository::new(conn.clone());
    let current = Version::new(1, 0, 0);
    let state =
        UpdateState::load(current.clone(), &conn.lock().unwrap(), dirs.updates()).unwrap();
    let mut progress = state.progress.into_inner().unwrap();
    let now = Instant::now();
    assert!(progress.begin(false, 1, now).is_none());

    progress.save_onboarding_done(&settings, "true").unwrap();
    let state = UpdateState::load(current, &conn.lock().unwrap(), dirs.updates()).unwrap();
    assert!(state.progress.lock().unwrap().onboarding_done);
    let mut conn = conn.lock().unwrap();
    assert!(progress.begin(false, 1, now).is_some());
    progress.reset(&mut conn, &dirs.updates()).unwrap();
    progress.in_flight = None;
    assert!(progress.begin(false, 2, now).is_none());
}

#[test]
fn concurrent_manual_checks_join_the_same_in_flight_auto_check() {
    let mut progress = UpdateProgress {
        onboarding_done: true,
        ..Default::default()
    };
    let now = Instant::now();
    let (automatic, request) = progress.begin(false, 1, now).unwrap();
    let request = request.unwrap();
    let (manual, next) = progress.begin(true, 2, now).unwrap();
    assert!(next.is_none());
    assert!(progress.manual_check_requested);
    assert!(automatic.same_channel(&manual));
    assert!(progress.begin(false, 2, now).is_none());
    let (manual_again, next) = progress.begin(true, 2, now).unwrap();
    assert!(next.is_none());
    assert!(manual_again.same_channel(&request.result.subscribe()));
}

#[test]
fn successful_checks_persist_cache_and_failures_leave_it_intact() {
    let mut conn = settings_db();
    let mut progress = UpdateProgress::default();
    progress.finish(
        Ok(CheckResult::Fresh {
            release: Some(release("1.2.0")),
            etag: Some("\"release\"".into()),
        }),
        10,
        &mut conn,
    );
    let cached = CachedCheck::load(&conn).unwrap();
    assert_eq!(cached.checked_at, Some(10));
    assert_eq!(cached.etag.as_deref(), Some("\"release\""));
    assert_eq!(cached.release.unwrap().version, Version::new(1, 2, 0));

    progress.finish(Ok(CheckResult::Unchanged), 20, &mut conn);
    progress.finish(
        Err(Failure::new(CheckError::Offline, "offline")),
        30,
        &mut conn,
    );
    let current = Version::new(1, 0, 0);
    assert_eq!(CachedCheck::load(&conn).unwrap().checked_at, Some(20));
    assert_eq!(progress.snapshot(&current).status, Status::Error);
    assert!(progress.snapshot(&current).available);

    progress.finish(
        Ok(CheckResult::Fresh {
            release: None,
            etag: None,
        }),
        40,
        &mut conn,
    );
    let snapshot = progress.snapshot(&current);
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["currentVersion"],
        "1.0.0"
    );
    assert_eq!(snapshot.status, Status::UpToDate);
    assert_eq!(snapshot.last_checked_at, Some(40));
    assert!(!snapshot.available);
    assert!(CachedCheck::load(&conn).unwrap().etag.is_none());
    progress.finish(Ok(CheckResult::Unchanged), 50, &mut conn);
    assert_eq!(progress.snapshot(&current).last_checked_at, Some(40));
}

#[test]
fn skip_and_dismiss_apply_to_the_version_and_manual_checks_still_show_it() {
    let current = Version::new(1, 0, 0);
    let mut progress = UpdateProgress {
        cache: CachedCheck {
            release: Some(release("1.2.0")),
            ..Default::default()
        },
        skipped: Some(Version::new(1, 2, 0)),
        dismissed: Some(Version::new(1, 2, 0)),
        ..Default::default()
    };
    let snapshot = progress.snapshot(&current);
    assert!(!snapshot.available);
    assert!(snapshot.banner_dismissed);
    assert_eq!(snapshot.status, Status::Available);
    assert_eq!(snapshot.latest.unwrap().version, Version::new(1, 2, 0));
    progress.cache.release = Some(release("1.2.0+rebuilt"));
    assert!(!progress.snapshot(&current).available);
    progress.cache.release = Some(release("1.3.0"));
    assert!(progress.snapshot(&current).available);
    assert!(!progress.snapshot(&current).banner_dismissed);
}

#[test]
fn upgrade_clears_obsolete_skip_and_seeds_enabled_without_overwriting_a_choice() {
    let dirs = TestDirectory::new();
    let conn = settings_db();
    conn.execute(
        "INSERT INTO settings VALUES ('app.hotkey', 'Alt+X'), (?1, '1.2.0+old')",
        [SKIPPED_KEY],
    )
    .unwrap();
    crate::database::seed_defaults(&conn).unwrap();
    assert_eq!(
        SqliteSettingsRepository::get_raw(&conn, ENABLED_KEY)
            .unwrap()
            .as_deref(),
        Some("true")
    );
    conn.execute(
        "UPDATE settings SET value = 'false' WHERE key = ?",
        [ENABLED_KEY],
    )
    .unwrap();
    crate::database::seed_defaults(&conn).unwrap();
    assert_eq!(
        SqliteSettingsRepository::get_raw(&conn, ENABLED_KEY)
            .unwrap()
            .as_deref(),
        Some("false")
    );
    let _ = UpdateState::load(Version::new(1, 2, 0), &conn, dirs.updates()).unwrap();
    assert!(SqliteSettingsRepository::get_raw(&conn, SKIPPED_KEY)
        .unwrap()
        .is_none());
}

#[test]
fn wake_shortcut_is_seeded_preserved_on_upgrade_and_restored_on_reset() {
    let dirs = TestDirectory::new();
    let mut conn = settings_db();
    let wake = |conn: &Connection| SqliteSettingsRepository::get_raw(conn, "app.hotkey").unwrap().unwrap();
    crate::database::seed_defaults(&conn).unwrap();
    assert_eq!(wake(&conn), "Ctrl+Z");
    conn.execute("UPDATE settings SET value = 'Alt+Z' WHERE key = 'app.hotkey'", []).unwrap();
    crate::database::seed_defaults(&conn).unwrap();
    assert_eq!(wake(&conn), "Alt+Z");
    UpdateProgress::default().reset(&mut conn, &dirs.updates()).unwrap();
    assert_eq!(wake(&conn), "Ctrl+Z");
}

#[test]
fn reset_keeps_the_local_recording_pause() {
    let dirs = TestDirectory::new();
    let mut conn = settings_db();
    let value = r#""paused""#;
    conn.execute("INSERT INTO settings VALUES ('app.recording_pause', ?)", [value]).unwrap();
    UpdateProgress::default().reset(&mut conn, &dirs.updates()).unwrap();
    assert_eq!(
        SqliteSettingsRepository::get_raw(&conn, "app.recording_pause").unwrap().as_deref(),
        Some(value)
    );
}

#[test]
fn reset_clears_paste_format_rules() {
    let dirs = TestDirectory::new();
    let mut conn = settings_db();
    let rules = r#"[{"bundleId":"com.apple.Notes","name":"Notes","path":"/System/Applications/Notes.app","format":"plain"}]"#;
    conn.execute("INSERT INTO settings VALUES ('app.paste_format_rules', ?)", [rules]).unwrap();
    UpdateProgress::default().reset(&mut conn, &dirs.updates()).unwrap();
    assert_eq!(SqliteSettingsRepository::get_raw(&conn, "app.paste_format_rules").unwrap(), None);
}

#[test]
fn reset_restores_defaults_and_invalidates_an_in_flight_result() {
    use crate::database::AUTOSTART_FIRST_RUN_KEY;
    let dirs = TestDirectory::new();
    let mut conn = settings_db();
    let mut progress = UpdateProgress::default();
    progress.finish(
        Ok(CheckResult::Fresh {
            release: Some(release("1.2.0")),
            etag: Some("\"cached\"".into()),
        }),
        100,
        &mut conn,
    );
    conn.execute(
        "INSERT INTO settings VALUES (?1, 'false'), (?2, '1.2.0'), (?3, 'true'), (?4, 'true')",
        [ENABLED_KEY, SKIPPED_KEY, AUTOSTART_FIRST_RUN_KEY, AUTOSTART_OFF_PENDING_KEY],
    )
    .unwrap();
    let (_, request) = progress.begin(true, 101, Instant::now()).unwrap();
    progress.reset(&mut conn, &dirs.updates()).unwrap();
    assert_ne!(request.unwrap().generation, progress.generation);
    assert!(progress.in_flight.is_none());
    assert!(progress.cache.checked_at.is_none());
    for key in [
        CHECKED_KEY,
        RELEASE_KEY,
        ETAG_KEY,
        SKIPPED_KEY,
        DOWNLOAD_RETRY_KEY,
        INSTALL_ATTEMPT_KEY,
        INSTALL_REMINDED_KEY,
    ] {
        assert!(is_internal_setting(key));
        assert!(SqliteSettingsRepository::get_raw(&conn, key)
            .unwrap()
            .is_none());
    }
    assert!(!is_internal_setting(ENABLED_KEY));
    assert!(SqliteSettingsRepository::get_raw(&conn, AUTOSTART_FIRST_RUN_KEY)
        .unwrap()
        .is_none());
    assert_eq!(
        SqliteSettingsRepository::get_raw(&conn, AUTOSTART_OFF_PENDING_KEY).unwrap().as_deref(),
        Some("true"),
    );
    assert_eq!(
        SqliteSettingsRepository::get_raw(&conn, ENABLED_KEY)
            .unwrap()
            .as_deref(),
        Some("true")
    );
}
