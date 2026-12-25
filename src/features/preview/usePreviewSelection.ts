import { useLayoutEffect, useState, type RefObject } from "react";
import { hasOpenDialog } from "../app/useKeyboard";
import type { SelectionAction } from "./usePreviewActions";

export function selectedPreviewText(body: Element | null) {
  const field = document.activeElement;
  if ((field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) &&
      field.selectionStart !== field.selectionEnd) return "";
  const selection = window.getSelection();
  if (!body || !selection?.rangeCount || selection.isCollapsed) return "";
  const range = selection.getRangeAt(0).cloneRange();
  if (!range.intersectsNode(body)) return "";

  // 选区可以跨过图片文字的标题。按正文边界裁剪，再取原始文本节点，保留空格和换行。
  const bounds = document.createRange();
  bounds.selectNodeContents(body);
  if (range.compareBoundaryPoints(Range.START_TO_START, bounds) < 0) {
    range.setStart(bounds.startContainer, bounds.startOffset);
  }
  if (range.compareBoundaryPoints(Range.END_TO_END, bounds) > 0) {
    range.setEnd(bounds.endContainer, bounds.endOffset);
  }
  return range.toString();
}

export function usePreviewSelection(
  scroll: RefObject<HTMLDivElement | null>,
  onSelection: (action: SelectionAction, text: string) => void,
) {
  const [selected, setSelected] = useState(false);
  const text = () => selectedPreviewText(scroll.current?.querySelector(".preview-text, .preview-files") ?? null);
  const apply = (action: SelectionAction, repeat = false) => {
    const value = text();
    if (!value) return false;
    if (!repeat) onSelection(action, value);
    return true;
  };

  useLayoutEffect(() => {
    const update = () => setSelected(Boolean(text()));
    // macOS 的原生「复制」菜单也可能直接派发 copy，不经过网页的 keydown。
    const copy = (event: ClipboardEvent) => {
      if (event.defaultPrevented || hasOpenDialog() || !apply("copy")) return;
      event.preventDefault();
      event.stopPropagation();
    };
    document.addEventListener("selectionchange", update);
    window.addEventListener("copy", copy, true);
    return () => {
      document.removeEventListener("selectionchange", update);
      window.removeEventListener("copy", copy, true);
    };
  });

  return { selected, apply };
}
