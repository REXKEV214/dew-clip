// @vitest-environment happy-dom
import { useRef } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { sequentialMissingMessage } from "../../capsule/noticeMessages";
import { translations, type TranslationKey } from "../../locales";
import { ConfirmDialog, ToastContainer } from "../../shared/components/Overlays";
import { batchPasteCompleted, batchStopMessage, missingFilesConfirmation, pastePermissionError, targetPermissionNotice } from "./pasteNotices";
import { useOverlays } from "./useOverlays";
import { usePasteActions } from "./usePasteActions";

const zh = (key: string) => translations.zh[key as TranslationKey];
const en = (key: string) => translations.en[key as TranslationKey];

test("denied pastes distinguish a copied item from an untouched batch or queue", () => {
  for (const t of [zh, en]) {
    const copied = pastePermissionError("[validation] paste_target_copied Notes $&", t);
    expect(copied).toContain("Notes $&");
    expect(copied).toContain("⌘V");
    expect(pastePermissionError("[validation] paste_target_copied", t)).toBe(t("paste_target_copied"));
    expect(pastePermissionError("[validation] paste_target_denied", t)).toBe(t("paste_target_denied"));
    expect(pastePermissionError("[validation] paste_target_changed", t)).toBeNull();
    const denied = targetPermissionNotice(t, "备忘录");
    expect(denied).toContain("备忘录");
    expect(denied).not.toContain("⌘V");
    expect(pastePermissionError("[validation] paste_target_denied 备忘录", t)).toBe(denied);
    const stopped = { sent: 1, total: 3, stopReason: "paste_target_denied", blockedApp: "备忘录" } as const;
    expect(batchStopMessage(stopped, t)).toBe(denied + (t === zh ? "" : " ") + t("batch_stopped_one"));
  }
});

test("a batch adds missing punctuation and reports the commands already sent", () => {
  const permission = { sent: 0, total: 3, stopReason: "accessibility_permission_required" } as const;
  expect(batchStopMessage(permission, zh)).toBe("请在系统设置中允许 DewClip 自动粘贴。没有粘贴。");
  expect(batchStopMessage(permission, en)).toBe("Allow DewClip to paste automatically in System Settings. Nothing was pasted.");

  const failed = { sent: 2, total: 3, stopReason: "paste_keystroke_failed" } as const;
  expect(batchStopMessage(failed, zh)).toBe("粘贴按键没能发出。已发送 2 次粘贴，其余没有粘贴。");
  expect(batchStopMessage(failed, en)).toBe("Couldn’t send the paste keystroke. Sent 2 paste commands. The rest were skipped.");
});

test.each([
  { sent: 0, chinese: "没有粘贴。", english: "Nothing was pasted." },
  { sent: 1, chinese: "已发送 1 次粘贴，其余没有粘贴。", english: "Sent 1 paste command. The rest were skipped." },
  { sent: 2, chinese: "已发送 2 次粘贴，其余没有粘贴。", english: "Sent 2 paste commands. The rest were skipped." },
])("batch stops after $sent paste commands in both languages", ({ sent, chinese, english }) => {
  const switched = { sent, total: 5, stopReason: "paste_target_changed" } as const;
  expect(batchStopMessage(switched, zh)).toBe("目标应用已切换，" + chinese);
  expect(batchStopMessage(switched, en)).toBe("The target app changed. " + english);
  const changed = { sent, total: 5, stopReason: "clipboard_changed_during_paste" } as const;
  expect(batchStopMessage(changed, zh)).toBe(zh(changed.stopReason) + chinese);
  expect(batchStopMessage(changed, en)).toBe(en(changed.stopReason) + " " + english);
});

test("an unknown target stops before any paste and a completed batch has no stop message", () => {
  const unknown = { sent: 0, total: 0, stopReason: "paste_target_unavailable" } as const;
  expect(batchStopMessage(unknown, zh)).toBe("未能确定目标应用，没有粘贴。");
  expect(batchStopMessage(unknown, en)).toBe("Couldn’t identify the target app. Nothing was pasted.");
  expect(batchStopMessage({ sent: 5, total: 5, stopReason: null }, zh)).toBeNull();
  expect(batchStopMessage({ sent: 5, total: 5, stopReason: null }, en)).toBeNull();
});

test("only a nonempty, fully delivered batch can clear the search and filters", () => {
  expect(batchPasteCompleted({ sent: 3, total: 3, stopReason: null })).toBe(true);
  expect(batchPasteCompleted({ sent: 0, total: 0, stopReason: null })).toBe(false);
  expect(batchPasteCompleted({ sent: 1, total: 3, stopReason: null })).toBe(false);
  expect(batchPasteCompleted({ sent: 1, total: 3, stopReason: "paste_target_denied" })).toBe(false);
  expect(batchPasteCompleted({ sent: 1, total: 1, stopReason: "paste_keystroke_failed" })).toBe(false);
});

test("the panel resolves both missing-file messages through its usual translator", () => {
  expect(sequentialMissingMessage(1, zh)).toBe("缺少 1 个文件，已粘贴其余文件");
  expect(sequentialMissingMessage(2, zh)).toBe("缺少 2 个文件，已粘贴其余文件");
  expect(sequentialMissingMessage(1, en)).toBe("1 file missing. Pasted the rest.");
  expect(sequentialMissingMessage(2, en)).toBe("2 files missing. Pasted the rest.");
});

test("favorite file confirmations name the requested action and retry with exactly the missing paths", () => {
  const paths = ["/work/报价.pdf", "/work/说明.xlsx"];
  const error = "[validation] files_partially_missing " + JSON.stringify(paths);
  for (const t of [zh, en]) {
    for (const action of ["pasteFavorite", "copyFavorite"] as const) {
      const retries: string[][] = [];
      const dialog = missingFilesConfirmation(error, t, missing => retries.push(missing), action)!;
      expect(dialog.message).toContain("报价.pdf\n说明.xlsx");
      expect(dialog.message).not.toContain("history");
      expect(dialog.confirmLabel).toBe(t(action === "copyFavorite" ? "copy_remaining_files" : "paste_remaining_files"));
      expect(retries).toHaveLength(0);
      dialog.onConfirm();
      expect(retries).toEqual([paths]);
    }
  }
});

test("a partial file paste needs confirmation and retries only with the displayed selection", () => {
  const paths = ["报告.txt", "$&.xml", "summary.pdf", "file.png", "fifth.md"].map((name) => "/work/" + name);
  const error = "[validation] files_partially_missing " + JSON.stringify(paths);
  const retries: string[][] = [];
  const retry = (missing: string[]) => { retries.push(missing); };
  expect(missingFilesConfirmation("[validation] file_missing", zh, retry)).toBeNull();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  function Panel() {
    const { openConfirm, closeConfirm, confirmDialog, pushToast } = useOverlays(zh);
    const { failed } = usePasteActions({
      t: zh, openConfirm, closeConfirm, pushToast, hiddenAt: useRef(null),
      deleteAfterPaste: true, moveToTopAfterPaste: true, afterPaste: closeConfirm,
    });
    return <>
      <button onClick={() => failed(error, retry)}>Paste</button>
      <ConfirmDialog state={confirmDialog} confirmLabel={confirmDialog.confirmLabel ?? zh("confirm")}
        cancelLabel={zh("cancel")} onClose={closeConfirm} />
    </>;
  }
  const click = (selector: string) => flushSync(() => document.querySelector<HTMLButtonElement>(selector)!.click());
  try {
    flushSync(() => root.render(<Panel />));
    click("button");
    const message = document.querySelector('[role="dialog"]')!.textContent;
    expect(message).toContain("找不到 5 个文件");
    expect(message).toContain("报告.txt\n$&.xml\nsummary.pdf\nfile.png\n…");
    expect(message).not.toContain("/work/");
    expect(message).not.toContain("fifth.md");
    expect(message).toContain("只粘贴其余文件");
    click('[role="dialog"] button');
    expect(retries).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    click("button");
    click('[role="dialog"] .is-primary');
    expect(retries).toEqual([paths]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  } finally {
    root.unmount();
    host.remove();
  }
});

test("when paste hides the panel the stop message waits for the next show", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const message = batchStopMessage({ sent: 1, total: 3, stopReason: "paste_target_changed" }, zh)!;
  function Panel() {
    const { openConfirm, closeConfirm, pushToast, toasts } = useOverlays(zh);
    const hiddenAt = useRef<number | null>(Date.now());
    const { showPasteNotice, showPendingPasteNotice } = usePasteActions({
      t: zh, openConfirm, closeConfirm, pushToast, hiddenAt, deleteAfterPaste: false,
      moveToTopAfterPaste: true, afterPaste: closeConfirm,
    });
    return <>
      <button onClick={() => showPasteNotice(message)}>Stop</button>
      <button onClick={showPendingPasteNotice}>Show</button>
      <ToastContainer toasts={toasts} />
    </>;
  }
  try {
    flushSync(() => root.render(<Panel />));
    const [stop, show] = host.querySelectorAll("button");
    flushSync(() => stop.click());
    expect(host.querySelector(".toast")).toBeNull();
    flushSync(() => show.click());
    flushSync(() => show.click());
    expect(host.querySelectorAll(".toast")).toHaveLength(1);
    expect(host.querySelector(".toast")!.textContent).toBe(message);
  } finally {
    root.unmount();
  }
});
