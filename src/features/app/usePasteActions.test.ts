import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { CONTENT_UNAVAILABLE, copyOnlyFailureMessage, stoppedPasteMessage } from "./usePasteActions";

test("a paste stopped before anything was deleted says why", () => {
  expect(stoppedPasteMessage(new Error(`${CONTENT_UNAVAILABLE}: [internal] decrypt failed`))).toBe(
    "content_load_failed"
  );
  expect(stoppedPasteMessage("[validation] paste_target_unavailable")).toBe("paste_target_unavailable");
  expect(stoppedPasteMessage("[internal] paste_keystroke_failed")).toBe("paste_keystroke_failed");
  expect(stoppedPasteMessage("[validation] clipboard_snapshot_failed")).toBe("clipboard_snapshot_failed");
  expect(stoppedPasteMessage("[validation] clipboard_changed_during_paste")).toBe("clipboard_changed_during_paste");
  expect(stoppedPasteMessage("[validation] paste_copied_only")).toBe("paste_copied_only");
  expect(stoppedPasteMessage("[validation] sequential_release_modifiers")).toBe("sequential_release_modifiers");
  for (const code of ["ocr_busy", "ocr_unavailable", "ocr_image_too_large", "ocr_invalid_image", "clipboard_write_failed"] as const) {
    expect(stoppedPasteMessage(new Error(code))).toBe(code);
    expect(translations.en[code]).toBeTruthy();
    expect(translations.zh[code]).not.toBe(translations.en[code]);
  }
  expect(stoppedPasteMessage("[io] disk full")).toBeNull();
});

test("copy-only failures reuse the localized missing file and content messages", () => {
  for (const language of ["zh", "en"] as const) {
    const t = (key: string) => translations[language][key as TranslationKey];
    expect(copyOnlyFailureMessage("[io] file_missing", t)).toBe(t("file_missing"));
    expect(copyOnlyFailureMessage(new Error(CONTENT_UNAVAILABLE), t)).toBe(t("content_load_failed"));
    expect(copyOnlyFailureMessage("disk full", t)).toBe(t("copy_only_failed") + "disk full");
  }
});

test.each(["zh", "en"] as const)("Copy as One explains image-only rich text in %s", (language) => {
  const t = (key: string) => translations[language][key as TranslationKey];
  const message = copyOnlyFailureMessage("[validation] batch_copy_text_only", t);
  expect(message).toBe(translations[language].batch_copy_text_only);
  expect(message).not.toContain("batch_copy_text_only");
  expect(message).not.toContain("[validation]");
});

test("clipboard errors use shared messages for batch and sequential paste", () => {
  const snapshot = stoppedPasteMessage("[validation] clipboard_snapshot_failed") as TranslationKey;
  const changed = stoppedPasteMessage("[validation] clipboard_changed_during_paste") as TranslationKey;
  expect(translations.en[snapshot]).toBe("Couldn't save the current clipboard for restoration. Paste cancelled.");
  expect(translations.en[changed]).toBe("The clipboard changed during paste. Pasting stopped.");
  expect(translations.zh[snapshot]).toBe("无法保存剪贴板当前内容以便恢复，已取消粘贴。");
  expect(translations.zh[changed]).toBe("粘贴期间剪贴板有了新内容，已停止粘贴。");
});
