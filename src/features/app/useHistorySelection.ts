import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { entryKey, isEntry, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { usePreviewPointer, type PreviewEntry } from "../preview/useSpacePreview";

export interface SelectionKey extends EntryKey {
  source: "history" | "favorite";
}

interface Selection extends SelectionKey {
  explicit: boolean;
}

const sourceOf = (item: PreviewEntry) => item.favorite ? "favorite" : "history";

export const selectionKey = (item: PreviewEntry): SelectionKey => ({
  ...entryKey(item), source: sourceOf(item),
});

export const selectionIndex = (items: PreviewEntry[], key: SelectionKey | null) => {
  if (!key) return null;
  const index = items.findIndex(item => sourceOf(item) === key.source && isEntry(item, key));
  return index < 0 ? null : index;
};

function createSelection() {
  let key: Selection | null = null;
  const listeners = new Set<() => void>();
  return {
    get: () => key,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    set(item: PreviewEntry | undefined, explicit = false) {
      const next = item ? { ...selectionKey(item), explicit } : null;
      if (next?.source === key?.source && next?.id === key?.id &&
          next?.createdAt === key?.createdAt && next?.explicit === key?.explicit) return;
      key = next;
      listeners.forEach((listener) => listener());
    },
  };
}

export type HistorySelection = ReturnType<typeof createSelection>;

export const useHistorySelection = (
  items: PreviewEntry[],
  search: string,
  typeFilter: TypeFilter | null,
  ready: boolean,
  batchMode: boolean,
) => {
  const [selection] = useState(createSelection);
  const { hoveredCard, preferSelection } = usePreviewPointer();
  const [show, setShow] = useState(0);
  const previousRows = useRef(items);
  const deleting = useRef<Selection | null>(null);
  const replacementFrame = useRef<number | null>(null);

  // 旧记录从列表消失后，下一帧前到达的按键仍可能是对着旧记录按的。
  const consumeReplacement = useCallback(() => {
    if (replacementFrame.current === null) return false;
    cancelAnimationFrame(replacementFrame.current);
    replacementFrame.current = null;
    return true;
  }, []);
  const markReplacement = useCallback(() => {
    consumeReplacement();
    replacementFrame.current = requestAnimationFrame(() => { replacementFrame.current = null; });
  }, [consumeReplacement]);

  const getSelectedIndex = useCallback(() => selectionIndex(items, selection.get()), [items, selection]);
  const setSelectedIndex = useCallback((index: number | null) => {
    preferSelection();
    selection.set(index === null ? undefined : items[index], true);
  }, [items, selection, preferSelection]);
  const resetSelection = useCallback(() => {
    selection.set(undefined);
    setShow(value => value + 1);
  }, [selection]);

  // 置顶记录需先确认。只有实际执行键盘删除时才记住这次选择。
  const markKeyboardRemoval = useCallback((item: PreviewEntry) => {
    const selected = selection.get();
    if (selected && sourceOf(item) === selected.source && isEntry(item, selected)) deleting.current = selected;
  }, [selection]);

  useLayoutEffect(() => {
    preferSelection();
    deleting.current = null;
    selection.set(undefined);
    return () => { consumeReplacement(); };
  }, [batchMode, search, selection, show, typeFilter, consumeReplacement, preferSelection]);

  useLayoutEffect(() => {
    const before = previousRows.current;
    previousRows.current = items;
    if (batchMode || getSelectedIndex() !== null) return;
    const previous = selection.get();
    const removed = previous && previous === deleting.current;
    deleting.current = null;
    if (removed) {
      const index = selectionIndex(before, previous);
      if (index !== null) {
        // 删除和新复制可能一起到达，不能直接沿用旧的下标。
        const neighbor = before[index + 1] ?? before[index - 1];
        const next = neighbor && selectionIndex(items, selectionKey(neighbor));
        selection.set(items[next ?? Math.min(index, items.length - 1)], true);
        return;
      }
    }
    if (previous) markReplacement();
    selection.set(ready ? items[0] : undefined);
  }, [items, ready, search, typeFilter, batchMode, show, getSelectedIndex, selection, markReplacement]);

  return {
    selection, search, ready, getSelectedIndex, setSelectedIndex, resetSelection, hoveredCard, preferSelection,
    markKeyboardRemoval, markReplacement, consumeReplacement,
  };
};
