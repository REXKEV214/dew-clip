use super::*;
use std::sync::mpsc;
use std::time::Duration;

struct VideoSession {
    root: PathBuf,
    session: PathBuf,
    video: PathBuf,
    key: String,
    owner: EntryIdentity,
    history: SessionHistory,
    previews: SessionPreviews,
}

impl VideoSession {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("dewclip-session-video-{}", uuid::Uuid::new_v4()));
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        crate::app::data_directory::prepare_session(&data).unwrap();
        let session = crate::app::data_directory::session_storage_root(&data);
        let video = root.join("external.mov");
        fs::write(
            &video,
            include_bytes!("../../../../tests/media/preview.mov"),
        )
        .unwrap();
        let video = video.canonicalize().unwrap();
        let key = video_cache_key(&video, &fs::metadata(&video).unwrap());
        let entry = serde_json::from_value(serde_json::json!({
            "id": -1, "content": video, "content_type": "video", "source_app": "Finder",
            "timestamp": 12, "created_at": 12, "preview": "", "is_pinned": false
        }))
        .unwrap();
        Self {
            root,
            session,
            video,
            key,
            owner: EntryIdentity::from_entry(&entry),
            history: SessionHistory(std::sync::RwLock::new([entry].into())),
            previews: SessionPreviews::default(),
        }
    }

    fn build(&self) -> Result<String, AppError> {
        self.previews.build_for_entry(
            &self.root.join("data"),
            &self.history,
            Some(self.owner),
            || Ok(self.root.join("cache")),
            |cache| build_video_thumbnail(self.video.to_str().unwrap(), cache),
        )
    }
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn external_video_covers_and_failed_jobs_expire_with_the_session_entry() {
    for end in [false, true] {
        let clip = VideoSession::new();
        let dir = clip.session.join("thumbnails/entry--1-12");
        fs::create_dir_all(&dir).unwrap();
        let cover = dir.join(format!("{}.jpg", clip.key));
        if end {
            fs::write(
                &cover,
                include_bytes!("../../../../tests/media/preview.jpg"),
            )
            .unwrap();
            assert_eq!(Path::new(&clip.build().unwrap()), cover);
            assert_eq!(image::image_dimensions(&cover).unwrap(), (32, 24));
        } else {
            // A file at Quick Look's output-directory path forces a real I/O failure.
            fs::write(dir.join(format!(".ql-{}", clip.key)), []).unwrap();
            assert!(clip.build().is_err());
            assert!(cover.with_extension("none").is_file());
            clip.history.0.write().unwrap().clear();
        }
        clip.previews
            .sweep(&clip.session, &clip.history, end)
            .unwrap();
        assert!(matches!(clip.build(), Err(AppError::Validation(_))));
        assert!(!clip.root.join("cache").exists());
        assert!(!dir.exists());
        assert!(clip.video.is_file());
    }
}

#[test]
fn text_capture_is_published_while_a_session_video_cover_is_in_flight() {
    let clip = VideoSession::new();
    let (started, generating) = mpsc::channel();
    let (events, received) = mpsc::channel();
    let (capture_done, finished) = mpsc::channel();
    let generation = thumbnail_generation(&clip.session.join("thumbnails/entry--1-12"), &clip.key);
    let busy = generation.lock().unwrap();
    std::thread::scope(|threads| {
        let cover = threads.spawn(|| {
            clip.previews.build_for_entry(
                &clip.root.join("data"),
                &clip.history,
                Some(clip.owner),
                || Ok(clip.root.join("cache")),
                |cache| {
                    started.send(()).unwrap();
                    build_video_thumbnail(clip.video.to_str().unwrap(), cache)
                },
            )
        });
        generating.recv().unwrap();
        let mut entry = clip.history.0.write().unwrap().pop_front().unwrap();
        entry.id = -501;
        entry.content_type = "text".into();
        entry.content = "fresh capture".into();
        let root = &clip.root;
        let owner = clip.owner;
        threads.spawn(move || {
            crate::app::commands::history_cmd::publish_capture(
                &entry,
                root,
                &[owner],
                |old| events.send((old.id, None)).unwrap(),
                |new| events.send((new.id, Some(new.content))).unwrap(),
            );
            capture_done.send(()).unwrap();
        });
        let removed = received.recv_timeout(Duration::from_secs(2));
        let updated = received.recv_timeout(Duration::from_secs(2));
        let done = finished.recv_timeout(Duration::from_secs(2));
        drop(busy);
        let _ = cover.join().unwrap(); // Quick Look availability depends on the desktop session.
        assert_eq!(removed.unwrap(), (clip.owner.id, None));
        assert_eq!(updated.unwrap(), (-501, Some("fresh capture".into())));
        done.unwrap();
    });
    // An unrelated persistent cover can still be generating during the session sweep.
    let persistent_writer = THUMBNAIL_WRITERS.read().unwrap();
    let (swept, result) = mpsc::channel();
    std::thread::scope(|threads| {
        threads.spawn(|| {
            clip.previews
                .sweep(&clip.session, &clip.history, false)
                .unwrap();
            swept.send(()).unwrap();
        });
        let done = result.recv_timeout(Duration::from_secs(2));
        drop(persistent_writer);
        done.unwrap();
    });
    assert!(clip.build().is_err());
    assert!(!clip.session.join("thumbnails/entry--1-12").exists());
}
