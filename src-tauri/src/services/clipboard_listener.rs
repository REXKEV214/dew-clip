#![cfg(target_os = "macos")]

pub(super) mod selection;

use crate::global_state::{MonitorPause, MONITOR_PAUSE};
use crate::infrastructure::macos_api::clipboard::change_count;
use selection::{Change, SelectionFilter};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn has_pending_change(last: &mut isize, current: isize, monitor: &mut MonitorPause) -> bool {
    if let Some(discard_through) = monitor.discard_through.take() {
        *last = discard_through;
    }
    if monitor.is_user_paused() {
        *last = current;
    }
    !monitor.is_paused() && current != *last
}

fn snapshot_change<T>(
    last: &mut isize,
    current: isize,
    snapshot: &mut impl FnMut(isize, isize) -> Result<T, ()>,
) -> Result<T, ()> {
    let payload = snapshot(current, *last)?;
    *last = current;
    Ok(payload)
}

struct CaptureQueue<T> {
    filter: SelectionFilter<T>,
    sender: mpsc::Sender<T>,
}

pub(super) struct ClipboardMonitor<T> {
    // 只在决定是否入队时加锁，退出时不必等系统剪贴板的读取结束。
    queue: Mutex<Option<CaptureQueue<T>>>,
    drained: Mutex<mpsc::Receiver<()>>,
}

impl<T: Send + 'static> ClipboardMonitor<T> {
    fn new(mut capture: impl FnMut(T) + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let (done, drained) = mpsc::channel();
        std::thread::spawn(move || {
            for payload in receiver {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture(payload)))
                    .is_err()
                {
                    eprintln!(">>> [CLIPBOARD] capture panicked; continuing");
                }
            }
            let _ = done.send(());
        });
        Self {
            queue: Mutex::new(Some(CaptureQueue {
                filter: SelectionFilter::new(),
                sender,
            })),
            drained: Mutex::new(drained),
        }
    }

    fn observe(&self, change: Change<T>) {
        if let Some(queue) = self.queue.lock().unwrap().as_mut() {
            for capture in queue.filter.observe(change) {
                queue.sender.send(capture).expect("capture worker stopped");
            }
        }
    }

    fn should_read(&self, last: &mut isize, current: isize, monitor: &mut MonitorPause) -> bool {
        let mut queue = self.queue.lock().unwrap();
        let Some(queue) = queue.as_mut() else {
            return false;
        };
        // 暂停和恢复可能都发生在两次轮询之间。
        if monitor.is_user_paused() || monitor.discard_through.is_some() {
            if let Some(capture) = queue.filter.pause() {
                queue.sender.send(capture).expect("capture worker stopped");
            }
        }
        has_pending_change(last, current, monitor)
    }

    fn wait_for_poll(&self, interval: Duration) -> bool {
        let next_poll = Instant::now() + interval;
        loop {
            let wake_at = {
                let mut queue = self.queue.lock().unwrap();
                let Some(queue) = queue.as_mut() else {
                    return false;
                };
                let now = Instant::now();
                if let Some(capture) = queue.filter.flush_due(now) {
                    queue.sender.send(capture).expect("capture worker stopped");
                }
                if now >= next_poll {
                    return true;
                }
                // 到时只提交暂存内容，下一次轮询和确认的时刻保持不变。
                queue
                    .filter
                    .deadline()
                    .map_or(next_poll, |due| due.min(next_poll))
            };
            std::thread::sleep(wake_at.saturating_duration_since(Instant::now()));
        }
    }

    pub(super) fn stop(&self) {
        let Some(mut queue) = self.queue.lock().unwrap().take() else {
            return;
        };
        if let Some(capture) = queue.filter.flush() {
            queue.sender.send(capture).expect("capture worker stopped");
        }
        drop(queue);
        if let Err(error) = self
            .drained
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(2))
        {
            crate::error!("Waiting for clipboard captures before exit: {error}");
        }
    }
}

pub(super) fn listen_clipboard<T: Send + 'static>(
    mut snapshot: impl FnMut(isize, isize) -> Result<Change<T>, ()> + Send + 'static,
    capture: impl FnMut(T) + Send + 'static,
) -> Arc<ClipboardMonitor<T>> {
    let mut last = change_count();
    let listener = Arc::new(ClipboardMonitor::new(capture));
    let worker = listener.clone();
    std::thread::spawn(move || loop {
        if !worker.wait_for_poll(Duration::from_millis(80)) {
            return;
        }
        loop {
            let observed = {
                let mut monitor = MONITOR_PAUSE.lock().unwrap();
                let current = change_count();
                if !worker.should_read(&mut last, current, &mut monitor) {
                    break;
                }
                current
            };
            // Some sources add formats immediately after declaring the new value.
            if !worker.wait_for_poll(Duration::from_millis(8)) {
                return;
            }
            // Recheck after the delay and serialize the pasteboard read with a user pause.
            let mut monitor = MONITOR_PAUSE.lock().unwrap();
            let current = change_count();
            if !worker.should_read(&mut last, current, &mut monitor) {
                break;
            }
            if current != observed {
                continue;
            }
            match snapshot_change(&mut last, current, &mut snapshot) {
                Ok(change) => {
                    worker.observe(change);
                    break;
                }
                // 读取时内容已被替换，或 DewClip 还在写入其他格式。
                Err(()) => continue,
            }
        }
    });
    listener
}

#[cfg(test)]
mod tests {
    use super::selection::{Content, ObservedCopy};
    use super::{
        has_pending_change, snapshot_change, Change, ClipboardMonitor, Duration, Instant,
        SelectionFilter,
    };
    use crate::global_state::{
        MonitorPause, PAUSE_BATCH_PASTE, PAUSE_HOTKEY_RECORDING, PAUSE_USER,
    };
    use std::sync::mpsc;

    fn observed_copy(
        text: &'static str,
        at: Instant,
        age_ms: u64,
        delta: isize,
    ) -> Change<&'static str> {
        Change::Copy(ObservedCopy {
            content: Content::fingerprint(None, Some(text), None, None, None),
            captured_at: at,
            since_mouse_up: Some(Duration::from_millis(age_ms)),
            change_count_delta: delta,
            payload: text,
        })
    }

    #[test]
    fn poll_delivers_a_due_copy_without_another_change() {
        let (sender, captures) = mpsc::channel();
        let monitor = ClipboardMonitor::new(move |value| sender.send(value).unwrap());
        let at = Instant::now() - Duration::from_millis(220);
        monitor.observe(observed_copy("最后一次复制", at, 40, 1));
        assert!(monitor.wait_for_poll(Duration::from_millis(80)));
        assert_eq!(
            captures.recv_timeout(Duration::from_secs(1)).unwrap(),
            "最后一次复制"
        );
        monitor.stop();
        assert!(captures.try_recv().is_err());
    }

    #[test]
    fn user_pause_flushes_the_pending_copy_and_forgets_the_original_even_between_polls() {
        for during_pause in [true, false] {
            let (sender, captures) = mpsc::channel();
            let monitor = ClipboardMonitor::new(move |value| sender.send(value).unwrap());
            let mut pause = MonitorPause::default();
            let mut last = 10;
            let at = Instant::now();
            monitor.observe(observed_copy("公开内容", at, 40, 1));
            pause.pause(PAUSE_USER);
            if during_pause {
                assert!(!monitor.should_read(&mut last, 11, &mut pause));
            }
            pause.finish_user_pause(12);
            assert!(monitor.should_read(&mut last, 14, &mut pause));
            assert_eq!(last, 12);
            assert_eq!(
                captures.recv_timeout(Duration::from_secs(1)).unwrap(),
                "公开内容"
            );
            monitor.observe(observed_copy(
                "公开内容",
                at + Duration::from_millis(70),
                110,
                2,
            ));
            monitor.stop();
            assert_eq!(captures.try_iter().collect::<Vec<_>>(), ["公开内容"]);
        }
    }

    #[test]
    fn exit_drains_queued_then_pending_copies_and_stops_accepting_changes() {
        let (sender, captures) = mpsc::channel();
        let monitor = ClipboardMonitor::new(move |value| sender.send(value).unwrap());
        let at = Instant::now();
        monitor.observe(observed_copy("已入队", at, 700, 1));
        monitor.observe(observed_copy(
            "等待确认",
            at + Duration::from_millis(10),
            10,
            1,
        ));
        monitor.stop();
        monitor.observe(observed_copy("退出后", at + Duration::from_secs(1), 500, 1));
        assert!(!monitor.wait_for_poll(Duration::ZERO));
        assert_eq!(
            captures.try_iter().collect::<Vec<_>>(),
            ["已入队", "等待确认"]
        );
    }

    #[test]
    fn selecting_a_word_and_restoring_the_original_does_not_add_captures() {
        let mut last = 10;
        let start = Instant::now();
        let mut filter = SelectionFilter::new();
        let mut captures = Vec::new();
        for (count, text, elapsed_us, mouse_up_us) in [
            (11, "浏览器中复制的原文", 0, 800_000),
            (12, "划词", 1_040_000, 40_000),
            (13, "浏览器中复制的原文", 1_068_400, 68_400),
        ] {
            let change = snapshot_change(&mut last, count, &mut |current, previous| {
                Ok(Change::Copy(ObservedCopy {
                    content: Content::fingerprint(None, Some(text), None, None, None),
                    captured_at: start + Duration::from_micros(elapsed_us),
                    since_mouse_up: Some(Duration::from_micros(mouse_up_us)),
                    change_count_delta: current - previous,
                    payload: (text, mouse_up_us, current - previous),
                }))
            })
            .unwrap();
            captures.extend(filter.observe(change));
        }
        captures.extend(filter.flush_due(start + Duration::from_secs(2)));
        assert_eq!(captures, [("浏览器中复制的原文", 800_000, 1)]);
        assert_eq!(last, 13);
    }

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
