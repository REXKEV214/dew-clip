import { invoke } from "@tauri-apps/api/core";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import { isListTextTruncated } from "../../shared/lib/clipboardText";
import type { NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";

export function linePasteMenuItems(
  item: ClipboardEntry,
  active: boolean,
  t: Translate,
  onError: (error: unknown) => void,
): NativeMenuItem[] {
  if (!isTextEntry(item.content_type)) return [];
  const { content } = item;
  if (!isListTextTruncated(content) && content.split(/[\r\n]/).filter((line) => line.trim()).length < 2) return [];
  return [{
    text: t(active ? "sequential_add_lines" : "sequential_from_lines"),
    action: () => void invoke("start_sequential_from_lines", { entry: entryKey(item) }).catch(onError),
  }];
}
