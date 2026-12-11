#[cfg(target_os = "macos")]
fn has_pending_change(
    last: &mut isize,
    current: isize,
    monitor: &mut crate::global_state::MonitorPause,
) -> bool {
    if let Some(discard_through) = monitor.discard_through.take() {
        *last = discard_through;
    }
    if monitor.is_user_paused() {
        *last = current;
    }
    !monitor.is_paused() && current != *last
}

#[cfg(target_os = "macos")]
fn snapshot_change<T>(
    last: &mut isize,
    current: isize,
    snapshot: &mut impl FnMut(isize, isize) -> Result<Option<T>, ()>,
) -> Result<Option<T>, ()> {
    let payload = snapshot(current, *last)?;
    *last = current;
    Ok(payload)
}

#[cfg(target_os = "macos")]
pub fn listen_clipboard<T: Send + 'static>(
    mut snapshot: impl FnMut(isize, isize) -> Result<Option<T>, ()> + Send + 'static,
    mut capture: impl FnMut(T) + Send + 'static,
) {
    use crate::global_state::MONITOR_PAUSE;
    use crate::infrastructure::macos_api::clipboard::change_count;
    use std::sync::mpsc;
    use std::time::Duration;

    let (sender, receiver) = mpsc::channel();
    let mut last = change_count();
    std::thread::spawn(move || {
        for payload in receiver {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture(payload))).is_err()
            {
                eprintln!(">>> [CLIPBOARD] capture panicked; continuing");
            }
        }
    });

    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(80));
        loop {
            let observed = {
                let mut monitor = MONITOR_PAUSE.lock().unwrap();
                let current = change_count();
                if !has_pending_change(&mut last, current, &mut monitor) {
                    break;
                }
                current
            };
            // Some sources add formats immediately after declaring the new value.
            std::thread::sleep(Duration::from_millis(8));
            // Recheck after the delay and serialize the pasteboard read with a user pause.
            let mut monitor = MONITOR_PAUSE.lock().unwrap();
            let current = change_count();
            if !has_pending_change(&mut last, current, &mut monitor) {
                break;
            }
            if current != observed {
                continue;
            }
            match snapshot_change(&mut last, current, &mut snapshot) {
                Ok(payload) => {
                    if let Some(payload) = payload {
                        if sender.send(payload).is_err() {
                            return;
                        }
                    }
                    break;
                }
                // A newer change replaced the data before it could be queued.
                Err(()) => continue,
            }
        }
    });
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{has_pending_change, snapshot_change};
    use crate::global_state::{MonitorPause, PAUSE_BATCH_PASTE, PAUSE_HOTKEY_RECORDING, PAUSE_USER};

    #[test]
    fn clipboard_change_remains_pending_until_monitor_resumes() {
        let mut last = 10;
        let mut monitor = MonitorPause::default();
        monitor.pause(PAUSE_BATCH_PASTE);
        assert!(!has_pending_change(&mut last, 12, &mut monitor));
        monitor.resume(PAUSE_BATCH_PASTE);
        assert!(has_pending_change(&mut last, 12, &mut monitor));
        last = 12;
        assert!(!has_pending_change(&mut last, 12, &mut monitor));
    }

    #[test]
    fn resume_discards_even_a_copy_between_polls() {
        let mut last = 10;
        let mut monitor = MonitorPause::default();
        monitor.pause(PAUSE_USER);
        assert!(!has_pending_change(&mut last, 11, &mut monitor));
        monitor.finish_user_pause(12);
        assert!(!has_pending_change(&mut last, 12, &mut monitor));
        assert!(has_pending_change(&mut last, 13, &mut monitor));
        let delta = snapshot_change(&mut last, 13, &mut |current, previous| {
            Ok(Some(current - previous))
        })
        .unwrap();
        assert_eq!(delta, Some(1));
    }

    #[test]
    fn skipped_snapshot_becomes_the_baseline_for_the_next_callback() {
        let mut last = 10;
        let skipped = snapshot_change(&mut last, 12, &mut |current, previous| {
            assert_eq!(current - previous, 2);
            Ok(None::<isize>)
        })
        .unwrap();
        assert_eq!(skipped, None);

        let delta = snapshot_change(&mut last, 13, &mut |current, previous| {
            Ok(Some(current - previous))
        })
        .unwrap();
        assert_eq!(delta, Some(1));
    }

    #[test]
    fn replaced_snapshot_keeps_the_previous_baseline_for_the_retry() {
        let mut last = 10;
        let replaced = snapshot_change::<isize>(&mut last, 11, &mut |_, _| Err(()));
        assert!(replaced.is_err());

        let delta = snapshot_change(&mut last, 12, &mut |current, previous| {
            Ok(Some(current - previous))
        })
        .unwrap();
        assert_eq!(delta, Some(2));
    }

    #[test]
    fn user_pause_discards_privately_while_other_owners_keep_their_hold() {
        let mut last = 10;
        let mut monitor = MonitorPause::default();
        monitor.pause(PAUSE_HOTKEY_RECORDING);
        monitor.pause(PAUSE_BATCH_PASTE);
        monitor.pause(PAUSE_USER);
        monitor.finish_user_pause(12);
        assert!(!has_pending_change(&mut last, 13, &mut monitor));
        monitor.resume(PAUSE_HOTKEY_RECORDING);
        assert!(!has_pending_change(&mut last, 13, &mut monitor));
        monitor.resume(PAUSE_BATCH_PASTE);
        assert!(!has_pending_change(&mut last, 12, &mut monitor));
        assert!(has_pending_change(&mut last, 13, &mut monitor));
    }
}

