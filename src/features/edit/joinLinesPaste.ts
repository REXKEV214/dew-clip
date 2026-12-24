import { invoke } from "@tauri-apps/api/core";
import { entryKey, entryMatchesType, type EntryKey } from "../../shared/lib/clipboardTypes";
import { readClipboardText } from "../../shared/lib/clipboardText";
import { joinWrappedLines } from "../../shared/lib/joinWrappedLines";
import type { NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";

export function joinLinesMenu(entry: ClipboardEntry, t: Translate, action: () => void): NativeMenuItem[] {
  if (!entryMatchesType(entry.content_type, "text")) return [];
  // 历史列表只返回前 2000 个字符，后面仍可能有换行。
  const truncated = entry.content.length > 2000 && entry.content.endsWith("... [Truncated for speed]");
  return truncated || /[\r\n]/.test(entry.content) ? [{ text: t("join_lines"), action }] : [];
}

type AfterUse = { deleteAfterUse: boolean; moveToTop: boolean };

export function joinedPasteRequest(text: string, source: EntryKey, afterUse: AfterUse) {
  return { text: joinWrappedLines(text), source, ...afterUse };
}

export async function pasteJoinedLines(entry: ClipboardEntry, afterUse: AfterUse) {
  const source = entryKey(entry);
  const full = await readClipboardText(source);
  await invoke("paste_text", joinedPasteRequest(full, source, afterUse));
}
