use crate::services::clipboard::normalize_clipboard_line_endings;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const MOUSE_UP_WINDOW: Duration = Duration::from_millis(300);
const RESTORE_WINDOW: Duration = Duration::from_millis(250);

#[derive(PartialEq, Eq)]
pub enum Content {
    Unknown,
    Private,
    Known {
        files: Option<Vec<String>>,
        text: Option<[u8; 32]>,
        html: Option<[u8; 32]>,
        rtf: Option<[u8; 32]>,
        image: Option<(&'static str, [u8; 32])>,
    },
}

impl Content {
    pub fn fingerprint(
        files: Option<&[String]>,
        text: Option<&str>,
        html: Option<&str>,
        rtf: Option<&[u8]>,
        image: Option<&(Vec<u8>, &'static str)>,
    ) -> Self {
        if files.is_none() && text.is_none() && html.is_none() && rtf.is_none() && image.is_none() {
            return Self::Unknown;
        }
        // 当前内容可能要保留到下次复制，只留摘要，避免长期持有图片和富文本。
        Self::Known {
            files: files.map(|paths| paths.to_vec()),
            text: text.map(|text| {
                if text.contains('\r') {
                    Sha256::digest(normalize_clipboard_line_endings(text)).into()
                } else {
                    Sha256::digest(text).into()
                }
            }),
            html: html.map(|html| Sha256::digest(html).into()),
            rtf: rtf.map(|rtf| Sha256::digest(rtf).into()),
            image: image.map(|(bytes, extension)| (*extension, Sha256::digest(bytes).into())),
        }
    }

    fn matches_known(&self, other: &Self) -> bool {
        matches!(self, Self::Known { .. }) && self == other
    }
}

pub enum Change<T> {
    // DewClip 自己写入或带私密标记的变化只更新当前内容。
    Baseline(Content),
    Copy(ObservedCopy<T>),
}

pub struct ObservedCopy<T> {
    pub content: Content,
    pub captured_at: Instant,
    pub since_mouse_up: Option<Duration>,
    pub change_count_delta: isize,
    pub payload: T,
}

struct PendingCopy<T> {
    first: ObservedCopy<T>,
    repeated: bool,
}

pub struct SelectionFilter<T> {
    current: Content,
    pending: Option<PendingCopy<T>>,
}

impl<T> SelectionFilter<T> {
    pub fn new() -> Self {
        Self {
            current: Content::Unknown,
            pending: None,
        }
    }

    pub fn observe(&mut self, change: Change<T>) -> Vec<T> {
        let mut ready = Vec::new();
        let copy = match change {
            Change::Baseline(content) => {
                ready.extend(self.flush());
                self.current = content;
                return ready;
            }
            Change::Copy(copy) => copy,
        };
        let near_mouse_up = copy
            .since_mouse_up
            .is_some_and(|age| age <= MOUSE_UP_WINDOW)
            && copy.change_count_delta > 0;
        if let Some(pending) = &mut self.pending {
            if near_mouse_up
                && copy
                    .captured_at
                    .checked_duration_since(pending.first.captured_at)
                    .is_some_and(|elapsed| elapsed < RESTORE_WINDOW)
                && matches!(self.current, Content::Known { .. })
                && matches!(pending.first.content, Content::Known { .. })
            {
                // 两次写入后仍是原内容，与一次轮询看到计数增加两次的处理一致。
                if !pending.repeated && copy.content == self.current {
                    self.pending = None;
                    return ready;
                }
                // 新内容已重复出现，之后即使回到原文也要提交首次采集。
                if copy.content == pending.first.content {
                    pending.repeated = true;
                    return ready;
                }
            }
            ready.extend(self.flush());
        }
        if !near_mouse_up {
            self.current = copy.content;
            ready.push(copy.payload);
            return ready;
        }
        // 两次轮询之间已写回，监听线程只看到了原内容。
        if copy.change_count_delta >= 2 && copy.content.matches_known(&self.current) {
            return ready;
        }
        self.pending = Some(PendingCopy {
            first: copy,
            repeated: false,
        });
        ready
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending
            .as_ref()
            .map(|pending| pending.first.captured_at + RESTORE_WINDOW)
    }

    pub fn flush_due(&mut self, now: Instant) -> Option<T> {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            return self.flush();
        }
        None
    }

    pub fn flush(&mut self) -> Option<T> {
        let first = self.pending.take()?.first;
        self.current = first.content;
        Some(first.payload)
    }

    pub fn pause(&mut self) -> Option<T> {
        let capture = self.flush();
        self.current = Content::Unknown;
        capture
    }
}

#[cfg(test)]
mod tests;
