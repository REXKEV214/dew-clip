import type { ClipboardEntry } from "../../shared/types";
import { entryKey, entryMatchesType, isEntry, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { setBounded } from "../../shared/lib/boundedCache";

/*
 * The loaded part of the history, always in display order and holding only
 * rows of the current tab. Its length is therefore the backend offset of the
 * next page: every insert and removal below keeps that true.
 */

const activityAt = (item: ClipboardEntry) => item.sort_at || item.timestamp;

export function pendingHistoryRows(rows: ClipboardEntry[], previousFilter: string | undefined,
  filter: string | undefined, type: TypeFilter | null) {
  // 文字变化时沿用屏幕上的结果。来源或日期变化后，须等后端重新确定命中的复制。
  if (previousFilter !== filter) return [];
  return type ? rows.filter((item) => entryMatchesType(item.content_type, type)) : rows;
}

/** The backend's default (manual) order: pins by their order, then newest activity. */
export const compareEntries = (a: ClipboardEntry, b: ClipboardEntry) => {
  if (a.is_pinned !== b.is_pinned) return a.is_pinned ? -1 : 1;
  if (a.is_pinned) {
    const byOrder = (b.pinned_order || 0) - (a.pinned_order || 0);
    if (byOrder) return byOrder;
  }
  return activityAt(b) - activityAt(a) || b.id - a.id;
};

/**
 * A new or changed entry, put where the backend would list it. One that sorts
 * after every loaded row while more pages exist belongs to a later page: it
 * is left for that page, or the next page's offset would skip a row.
 */
export const insertEntry = (
  list: ClipboardEntry[],
  entry: ClipboardEntry,
  filter: TypeFilter | null,
  hasMore: boolean,
  last = list[list.length - 1],
): ClipboardEntry[] => {
  const previous = list.find((item) => item.id === entry.id);
  if (previous && (previous.created_at ?? 0) > (entry.created_at ?? 0)) return list;
  const rest = previous ? list.filter((item) => item.id !== entry.id) : list;
  if (!entryMatchesType(entry.content_type, filter)) return rest;
  if (hasMore && (!last || compareEntries(entry, last) > 0)) return rest;
  let at = rest.findIndex((item) => compareEntries(entry, item) < 0);
  if (at < 0) at = rest.length;
  return [...rest.slice(0, at), entry, ...rest.slice(at)];
};

export const removeIdentities = (list: ClipboardEntry[], keys: Iterable<EntryKey>): ClipboardEntry[] => {
  const byId = new Map(Array.from(keys, (key) => [key.id, key]));
  const next = list.filter((item) => {
    const key = byId.get(item.id);
    return !key || !isEntry(item, key);
  });
  return next.length === list.length ? list : next;
};

export function removedEntries() {
  const entries = new Map<string, true>();
  const key = (entry: EntryKey) => `${entry.id}:${entry.createdAt}`;
  return {
    remember: (entry: EntryKey) => setBounded(entries, key(entry), true, 5000),
    forget: (restored: EntryKey[]) => {
      for (const entry of restored) {
        if (entries.size === 0) break;
        entries.delete(key(entry));
      }
    },
    has: (entry: EntryKey) => entries.has(key(entry)),
  };
}

export const promoteEntry = (
  list: ClipboardEntry[], previous: EntryKey, entry: ClipboardEntry,
  filter: TypeFilter | null, hasMore: boolean,
) => insertEntry(list.filter((item) => !isEntry(item, previous) && item.id !== entry.id),
  entry, filter, hasMore, list[list.length - 1]);

export const restoreDeletedEntry = (
  list: ClipboardEntry[], identity: EntryKey, entry: ClipboardEntry,
  filter: TypeFilter | null, hasMore: boolean, boundary?: ClipboardEntry,
) => isEntry(entry, identity) ? insertEntry(list, entry, filter, hasMore, boundary) : list;

/** Keep mounted cards' row objects when a bulk change didn't touch them. */
export const reuseRows = (previous: ClipboardEntry[], next: ClipboardEntry[]): ClipboardEntry[] => {
  if (!previous.length || !next.length) return next;
  const byId = new Map(previous.map((row) => [row.id, row]));
  return next.map((row) => {
    const old = byId.get(row.id);
    if (!old) return row;
    const fields = Object.keys(row) as (keyof ClipboardEntry)[];
    if (fields.length !== Object.keys(old).length) return row;
    return fields.every((field) => {
      if (field === "match_excerpt") {
        return old.match_excerpt?.source === row.match_excerpt?.source &&
          old.match_excerpt?.text === row.match_excerpt?.text;
      }
      if (field === "matched_copy") {
        return old.matched_copy?.source_app === row.matched_copy?.source_app &&
          old.matched_copy?.source_app_path === row.matched_copy?.source_app_path &&
          old.matched_copy?.copied_at === row.matched_copy?.copied_at;
      }
      const before = old[field];
      const after = row[field];
      return before === after || (Array.isArray(before) && Array.isArray(after) &&
        before.length === after.length && before.every((value, index) => value === after[index]));
    }) ? old : row;
  });
};

export const removeEntries = (list: ClipboardEntry[], ids: Iterable<number>): ClipboardEntry[] => {
  const gone = new Set(ids);
  const next = list.filter((item) => !gone.has(item.id));
  return next.length === list.length ? list : next;
};

/** The next page, minus rows already shown. */
export const appendPage = (list: ClipboardEntry[], page: ClipboardEntry[]): ClipboardEntry[] => {
  if (!page.length) return list;
  // 翻页时只为新页分配集合，避免每次为所有已显示记录重复分配内存。
  const incoming = new Set(page.map((item) => item.id));
  for (const item of list) incoming.delete(item.id);
  return list.concat(page.filter((item) => incoming.has(item.id)));
};

/** A refresh reloads everything shown, however long, not just the first page. */
export const refreshCount = (loaded: number, pageSize: number) => Math.max(pageSize, loaded);

export async function readNextHistoryPage(
  loaded: ClipboardEntry[], size: number,
  read: (offset: number, limit: number) => Promise<ClipboardEntry[]>,
) {
  const boundary = loaded[loaded.length - 1];
  const overlap = boundary ? 1 : 0;
  const page = await read(loaded.length - overlap, size + overlap + 1);
  if (boundary && (!page[0] || !isEntry(page[0], entryKey(boundary)))) {
    // SQLite already changed the offset, even if the event is still in transit.
    const count = loaded.length + size;
    const prefix = await read(0, count + 1);
    return { rows: reuseRows(loaded, prefix.slice(0, count)), more: prefix.length > count };
  }
  return { rows: appendPage(loaded, page.slice(overlap, overlap + size)), more: page.length > overlap + size };
}
