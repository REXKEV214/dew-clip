import { invoke } from "@tauri-apps/api/core";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import type { NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";

// prepare_list_item 只发前 2000 个字符。此时只有后端能确定全文的行数。
const truncation = "... [Truncated for speed]";

export function linePasteMenuItems(
  item: ClipboardEntry,
  active: boolean,
  t: Translate,
  onError: (error: unknown) => void,
): NativeMenuItem[] {
  if (!isTextEntry(item.content_type)) return [];
  const { content } = item;
  const truncated = content.endsWith(truncation) && Array.from(content.slice(0, -truncation.length)).length === 2000;
  if (!truncated && content.split(/[\r\n]/).filter((line) => line.trim()).length < 2) return [];
  return [{
    text: t(active ? "sequential_add_lines" : "sequential_from_lines"),
    action: () => void invoke("start_sequential_from_lines", { entry: entryKey(item) }).catch(onError),
  }];
}
