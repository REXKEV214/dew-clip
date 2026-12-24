import { useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import { CONTENT_UNAVAILABLE } from "../../shared/lib/clipboardText";
import { pasteJoinedLines } from "../edit/joinLinesPaste";

/** Files and media are read by id on the backend; sending their content is waste. */
const contentFor = (entry: ClipboardEntry) => (isTextEntry(entry.content_type) ? entry.content : "");

export type PasteFormat = "original" | "plain" | "markdown" | "join";
export { CONTENT_UNAVAILABLE };

const copyContentMessage = (error: unknown): string | null => {
  const text = String(error);
  if (text.includes("clipboard_write_failed")) return "clipboard_write_failed";
  if (text.includes("file_missing")) return "file_missing";
  if (text.includes(CONTENT_UNAVAILABLE)) return "content_load_failed";
  return null;
};

export const copyOnlyFailureMessage = (error: unknown, t: Translate) => {
  const message = copyContentMessage(error);
  return message ? t(message) : t("copy_only_failed") + String(error);
};

/** Error codes from a paste that stopped before anything was deleted, and their messages. */
const STOPPED_PASTE_MESSAGES: Record<string, string> = {
  paste_copied_only: "paste_copied_only",
  sequential_release_modifiers: "sequential_release_modifiers",
  ocr_busy: "ocr_busy",
  ocr_unavailable: "ocr_unavailable",
  ocr_invalid_image: "ocr_invalid_image",
  ocr_image_too_large: "ocr_image_too_large",
  paste_target_unavailable: "paste_target_unavailable",
  paste_keystroke_failed: "paste_keystroke_failed",
  clipboard_snapshot_failed: "clipboard_snapshot_failed",
  clipboard_changed_during_paste: "clipboard_changed_during_paste",
};

export const stoppedPasteMessage = (error: unknown): string | null => {
  const text = String(error);
  const code = Object.keys(STOPPED_PASTE_MESSAGES).find((key) => text.includes(key));
  return copyContentMessage(text) ?? (code ? STOPPED_PASTE_MESSAGES[code] : null);
};

interface PasteOptions {
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  deleteAfterPaste: boolean;
  moveToTopAfterPaste: boolean;
  /** The list goes back to normal after a paste. */
  afterPaste: () => void;
}

export const usePasteActions = ({ t, pushToast, deleteAfterPaste, moveToTopAfterPaste, afterPaste }: PasteOptions) => {
  const failed = useCallback(
    (error: unknown) => {
      const text = String(error);
      // The backend event opens the permission prompt.
      if (text.includes("accessibility_permission_required")) return;
      if (text.includes("ocr_no_text")) return pushToast(t("ocr_no_text"));
      const stopped = stoppedPasteMessage(text);
      if (stopped) return pushToast(t(stopped), 3000);
      pushToast(t("copy_failed") + text, 3000);
    },
    [pushToast, t]
  );

  const afterUse = useCallback(
    (entry: ClipboardEntry) => ({
      deleteAfterUse: deleteAfterPaste && !entry.is_pinned,
      moveToTop: moveToTopAfterPaste,
    }),
    [deleteAfterPaste, moveToTopAfterPaste]
  );

  const paste = useCallback(
    async (entry: ClipboardEntry, format: PasteFormat = "original") => {
      const { deleteAfterUse, moveToTop } = afterUse(entry);
      try {
        if (format === "join") {
          await pasteJoinedLines(entry, { deleteAfterUse, moveToTop });
        } else if (format === "markdown") {
          await invoke("paste_entry_as_markdown", { ...entryKey(entry), deleteAfterUse, moveToTop });
        } else {
          await invoke("copy_to_clipboard", {
            content: contentFor(entry),
            contentType: entry.content_type,
            paste: true,
            ...entryKey(entry),
            deleteAfterUse,
            pasteWithFormat: format === "original",
            moveToTop,
          });
        }
        afterPaste();
      } catch (error) {
        failed(error);
      }
    },
    [afterPaste, afterUse, failed]
  );

  const pasteImageText = useCallback(
    async (entry: ClipboardEntry) => {
      try {
      await invoke("paste_image_text", { ...entryKey(entry), ...afterUse(entry) });
        afterPaste();
      } catch (error) {
        failed(error);
      }
    },
    [afterPaste, afterUse, failed]
  );

  const copyOnly = useCallback(
    async (entry: ClipboardEntry) => {
      try {
        await invoke("copy_to_clipboard", {
          content: contentFor(entry),
          contentType: entry.content_type,
          ...entryKey(entry),
          paste: false,
          pasteWithFormat: true,
          deleteAfterUse: false,
          moveToTop: false,
        });
        pushToast(t("copied_to_clipboard"), 1500);
      } catch (error) {
        pushToast(copyOnlyFailureMessage(error, t), 3000);
      }
    },
    [pushToast, t]
  );

  return { paste, pasteImageText, copyOnly, afterUse, failed };
};
