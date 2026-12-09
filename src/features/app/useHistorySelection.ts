import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { ClipboardEntry } from "../../shared/types";
import { entryKey, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { indexOfEntry } from "../batch/batchSelection";

function createSelection() {
  let key: EntryKey | null = null;
  const listeners = new Set<() => void>();
  return {
    get: () => key,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    set(next: EntryKey | null) {
      if (next?.id === key?.id && next?.createdAt === key?.createdAt) return;
      key = next;
      listeners.forEach((listener) => listener());
    },
  };
}

export type HistorySelection = ReturnType<typeof createSelection>;

export const useHistorySelection = (
  items: ClipboardEntry[],
  search: string,
  typeFilter: TypeFilter | null,
  selectFirst: boolean
) => {
  // Keep the entry picked when copies shift its position in the list.
  const [selection] = useState(createSelection);
  const itemsRef = useRef(items);
  itemsRef.current = items;

  const getSelectedIndex = useCallback(() => indexOfEntry(itemsRef.current, selection.get()), [selection]);
  const setSelectedIndex = useCallback((index: number | null) => {
    const entry = index === null ? undefined : itemsRef.current[index];
    selection.set(entry ? entryKey(entry) : null);
  }, [selection]);
  const clearSelection = useCallback(() => selection.set(null), [selection]);

  useLayoutEffect(clearSelection, [clearSelection, search, typeFilter]);
  useLayoutEffect(() => {
    if (getSelectedIndex() !== null) return;
    const first = selectFirst ? items[0] : undefined;
    selection.set(first ? entryKey(first) : null);
  }, [items, selectFirst, search, typeFilter, getSelectedIndex, selection]);

  return { selection, getSelectedIndex, setSelectedIndex, clearSelection };
};
