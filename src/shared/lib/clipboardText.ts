import { invoke } from "@tauri-apps/api/core";
import type { ClipboardEntry } from "../types";
import { entryKey, type EntryKey } from "./clipboardTypes";

export const CONTENT_UNAVAILABLE = "content_unavailable";

// prepare_list_item 只返回前 2000 个 Unicode 字符，正文也可能恰好以这段标记结尾。
const truncation = "... [Truncated for speed]";
export function isListTextTruncated(content: string) {
  return content.endsWith(truncation) && Array.from(content.slice(0, -truncation.length)).length === 2000;
}

export async function readClipboardText(source: EntryKey) {
  try {
    return await invoke<string>("get_clipboard_content", { ...source });
  } catch (error) {
    throw new Error(`${CONTENT_UNAVAILABLE}: ${String(error)}`);
  }
}

/** 临时粘贴只提交文字，传入历史记录时才计次、移动或删除。 */
export function textPasteRequest(text: string, history?: {
  entry: ClipboardEntry;
  deleteAfterPaste: boolean;
  moveToTopAfterPaste: boolean;
}) {
  if (!history) return { text };
  return {
    text,
    source: entryKey(history.entry),
    deleteAfterUse: history.deleteAfterPaste && !history.entry.is_pinned,
    moveToTop: history.moveToTopAfterPaste,
  };
}
