import { joinSentences } from "../../shared/lib/errorMessage";
import type { ConfirmDialogState, Translate } from "../../shared/types";

export interface BatchPasteResult {
  sent: number;
  total: number;
  blockedApp?: string;
  stopReason: "paste_target_unavailable" | "paste_target_changed" | "clipboard_changed_during_paste" |
    "accessibility_permission_required" | "paste_target_denied" | "file_missing" | "paste_keystroke_failed" | "clipboard_write_failed" | null;
}

export function batchPasteCompleted({ sent, total, stopReason }: BatchPasteResult) {
  return stopReason === null && total > 0 && sent === total;
}

export function targetPermissionNotice(t: Translate, name: string, copied = false) {
  const key = copied ? "paste_target_copied" : "paste_target_denied";
  return name ? t(key + "_app").replace("{app}", () => name) : t(key);
}

export function pastePermissionError(detail: string, t: Translate) {
  const match = /^\[validation\] (paste_target_copied|paste_target_denied)(?: (.*))?$/s.exec(detail);
  return match ? targetPermissionNotice(t, match[2] ?? "", match[1] === "paste_target_copied") : null;
}

export function batchStopMessage({ sent, stopReason, blockedApp }: BatchPasteResult, t: Translate) {
  if (!stopReason) return null;
  if (stopReason === "paste_target_unavailable") return t("batch_target_unavailable");
  const key = stopReason === "paste_target_changed" ? "batch_target_changed" : "batch_stopped";
  const suffix = sent === 0 ? "_none" : sent === 1 ? "_one" : "";
  const message = t(key + suffix).replace("{sent}", String(sent));
  if (stopReason === "paste_target_changed") return message;
  if (stopReason === "paste_target_denied") return joinSentences(t, targetPermissionNotice(t, blockedApp ?? ""), message);
  const reason = stopReason === "accessibility_permission_required" ? "sequential_permission_hint"
    : stopReason === "paste_keystroke_failed" ? "batch_keystroke_failed" : stopReason;
  return joinSentences(t, t(reason), message);
}

const PARTIAL_FILES = "[validation] files_partially_missing ";
const remainingHints = {
  paste: "paste_remaining_hint",
  pasteFavorite: "paste_favorite_remaining_hint",
  copyFavorite: "copy_remaining_hint",
};
export type MissingFilesAction = keyof typeof remainingHints;

export function missingFilesConfirmation(
  error: unknown, t: Translate, retry: (missing: string[]) => void, action: MissingFilesAction = "paste",
): Omit<ConfirmDialogState, "show"> | null {
  const detail = String(error);
  if (!detail.startsWith(PARTIAL_FILES)) return null;
  const paths: string[] = JSON.parse(detail.slice(PARTIAL_FILES.length));
  const names = paths.slice(0, 4).map((path) => {
    const name = Array.from(path.slice(path.lastIndexOf("/") + 1));
    return name.length > 36 ? name.slice(0, 22).join("") + "…" + name.slice(-12).join("") : name.join("");
  });
  if (paths.length > names.length) names.push("…");
  return {
    title: t(paths.length === 1 ? "paste_missing_file_one" : "paste_missing_files").replace("{count}", String(paths.length)),
    message: names.join("\n") + "\n\n" + t(remainingHints[action]),
    confirmLabel: t(action === "copyFavorite" ? "copy_remaining_files" : "paste_remaining_files"),
    onConfirm: () => retry(paths),
  };
}
