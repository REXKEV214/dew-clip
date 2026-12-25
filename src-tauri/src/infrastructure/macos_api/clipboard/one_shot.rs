use super::{
    autoreleasepool, is_own_change, restore_to, snapshot_from, NSPasteboard, PasteboardSnapshot,
};
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 64 * 1024 * 1024;

pub struct OneShotClipboard {
    before: PasteboardSnapshot,
    before_count: isize,
    last_write: Option<isize>,
    last_content: Option<[u8; 32]>,
}

// 选词工具可能写回同一行。只保留上次写入的摘要，格式不同也算新复制。
fn fingerprint(snapshot: &PasteboardSnapshot) -> [u8; 32] {
    let mut hash = Sha256::new();
    for item in &snapshot.items {
        hash.update(item.len().to_le_bytes());
        let mut formats: Vec<_> = item.iter().collect();
        formats.sort_unstable_by_key(|(name, _)| name);
        for (name, data) in formats {
            hash.update(name.len().to_le_bytes());
            hash.update(name);
            hash.update(data.len().to_le_bytes());
            hash.update(data);
        }
    }
    hash.finalize().into()
}

impl OneShotClipboard {
    pub fn capture() -> Option<Self> {
        autoreleasepool(|_| Self::capture_from(&NSPasteboard::generalPasteboard()))
    }

    fn capture_from(pb: &NSPasteboard) -> Option<Self> {
        let before_count = pb.changeCount();
        let before = snapshot_from(pb, MAX_BYTES)?;
        (pb.changeCount() == before_count).then_some(Self {
            before,
            before_count,
            last_write: None,
            last_content: None,
        })
    }

    pub fn has_written(&self) -> bool {
        self.last_write.is_some()
    }

    pub fn before_write(&mut self) -> Option<isize> {
        autoreleasepool(|_| self.before_write_to(&NSPasteboard::generalPasteboard()))
    }

    fn same_as_last_write(&self, snapshot: &PasteboardSnapshot) -> bool {
        self.last_content
            .is_some_and(|last| last == fingerprint(snapshot))
    }

    fn before_write_to(&mut self, pb: &NSPasteboard) -> Option<isize> {
        let count = pb.changeCount();
        if count != self.last_write.unwrap_or(self.before_count) {
            let snapshot = snapshot_from(pb, MAX_BYTES)?;
            if !self.same_as_last_write(&snapshot) {
                self.before = snapshot;
                self.before_count = count;
                self.last_write = None;
                self.last_content = None;
            }
        }
        (pb.changeCount() == count).then_some(count)
    }

    pub fn note_write(&mut self, previous: isize) {
        autoreleasepool(|_| self.note_write_to(&NSPasteboard::generalPasteboard(), previous));
    }

    fn note_write_to(&mut self, pb: &NSPasteboard, previous: isize) {
        let count = pb.changeCount();
        if count != previous && is_own_change(count) {
            self.last_write = Some(count);
            self.last_content = snapshot_from(pb, MAX_BYTES)
                .filter(|_| pb.changeCount() == count)
                .as_ref()
                .map(fingerprint);
        }
    }

    pub fn restore(self) -> Result<(), String> {
        autoreleasepool(|_| self.restore_to(&NSPasteboard::generalPasteboard()))
    }

    fn restore_to(self, pb: &NSPasteboard) -> Result<(), String> {
        let Some(last_write) = self.last_write else {
            return Ok(());
        };
        let count = pb.changeCount();
        // 划词写回后也可能直接结束队列，再核对一次是否仍为上次写入的内容。
        if count == last_write
            || snapshot_from(pb, MAX_BYTES)
                .is_some_and(|snapshot| self.same_as_last_write(&snapshot))
        {
            restore_to(pb, &self.before, count)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        clear_for_own_write, NSArray, NSPasteboardTypeHTML, NSPasteboardTypeString, NSString,
    };
    use super::*;

    fn copy(pb: &NSPasteboard, text: &str) {
        pb.clearContents();
        assert!(unsafe { pb.setString_forType(&NSString::from_str(text), NSPasteboardTypeString) });
    }

    fn paste(pb: &NSPasteboard, clipboard: &mut OneShotClipboard, text: &str) {
        let previous = clipboard.before_write_to(pb).unwrap();
        {
            let _write = clear_for_own_write(pb);
            assert!(unsafe {
                pb.setString_forType(&NSString::from_str(text), NSPasteboardTypeString)
            });
        }
        clipboard.note_write_to(pb, previous);
    }

    fn text(pb: &NSPasteboard) -> String {
        unsafe { pb.stringForType(NSPasteboardTypeString) }
            .unwrap()
            .to_string()
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn an_unreadable_copy_blocks_the_next_line_and_survives_queue_end() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            paste(&pb, &mut clipboard, "姓名");

            let types = NSArray::from_retained_slice(&[
                NSString::from_str("org.dewclip.test.unavailable"),
            ]);
            let count = unsafe { pb.declareTypes_owner(&types, None) };
            assert!(OneShotClipboard::capture_from(&pb).is_none());
            assert!(clipboard.before_write_to(&pb).is_none());
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(pb.changeCount(), count);
            assert_eq!(pb.types().unwrap(), types);
            pb.clearContents();
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn restores_the_latest_copy_between_pastes_instead_of_the_initial_clipboard() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            paste(&pb, &mut clipboard, "姓名");
            copy(&pb, "中途复制的新资料");
            paste(&pb, &mut clipboard, "地址");
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(text(&pb), "中途复制的新资料");
            pb.clearContents();
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn a_selection_tool_restoring_the_last_line_does_not_replace_the_saved_copy() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            copy(&pb, "粘贴前的新内容");
            paste(&pb, &mut clipboard, "  姓名");
            copy(&pb, "选词");
            copy(&pb, "  姓名");
            paste(&pb, &mut clipboard, "地址");
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(text(&pb), "粘贴前的新内容");
            pb.clearContents();
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn ending_the_queue_after_selection_writes_back_a_line_restores_the_saved_copy() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            paste(&pb, &mut clipboard, "姓名");
            copy(&pb, "选词");
            copy(&pb, "姓名");
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(text(&pb), "原剪贴板");
            pb.clearContents();
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn copying_the_same_line_with_formatting_preserves_the_new_copy() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            paste(&pb, &mut clipboard, "姓名");
            copy(&pb, "姓名");
            let html = NSString::from_str("<b>姓名</b>");
            assert!(unsafe { pb.setString_forType(&html, NSPasteboardTypeHTML) });
            paste(&pb, &mut clipboard, "地址");
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(text(&pb), "姓名");
            assert_eq!(
                unsafe { pb.stringForType(NSPasteboardTypeHTML) }.unwrap(),
                html
            );
            pb.clearContents();
        });
    }

    #[test]
    #[ignore = "requires the macOS pasteboard server"]
    fn a_later_copy_after_the_last_write_is_not_overwritten() {
        autoreleasepool(|_| {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            copy(&pb, "原剪贴板");
            let mut clipboard = OneShotClipboard::capture_from(&pb).unwrap();
            paste(&pb, &mut clipboard, "姓名");
            copy(&pb, "新内容");
            clipboard.restore_to(&pb).unwrap();
            assert_eq!(text(&pb), "新内容");
            pb.clearContents();
        });
    }
}
