import { describe, expect, test } from "vitest";
import type { ClipboardEntry } from "../../shared/types";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { DatabaseSync } from "node:sqlite";
import { appendPage, compareEntries, insertEntry, promoteEntry, readNextHistoryPage, removedEntries, refreshCount, removeEntries,
  pendingHistoryRows, removeIdentities, restoreDeletedEntry, reuseRows } from "./historyList";

const entry = (id: number, extra: Partial<ClipboardEntry> = {}): ClipboardEntry => ({
  id,
  content_type: "text",
  content: `text ${id}`,
  source_app: "Test",
  timestamp: id,
  sort_at: id,
  created_at: id,
  preview: `text ${id}`,
  is_pinned: false,
  ...extra,
});

const ids = (items: ClipboardEntry[]) => items.map((item) => item.id);

/** The backend: the stored rows in display order, paged by offset. */
class Store {
  rows: ClipboardEntry[];
  constructor(count: number) {
    this.rows = Array.from({ length: count }, (_, index) => entry(count - index));
  }
  page(offset: number, limit: number) {
    return this.rows.slice(offset, offset + limit);
  }
  add(row: ClipboardEntry) {
    this.rows = [...this.rows.filter((item) => item.id !== row.id), row].sort(compareEntries);
  }
  remove(id: number) {
    this.rows = this.rows.filter((item) => item.id !== id);
  }
  hasMoreThan(loaded: ClipboardEntry[]) {
    return loaded.length < this.rows.length;
  }
}

const PAGE = 10;

test("refreshes reuse unchanged excerpts and replace them when a different word or field matched", () => {
  const old = entry(1, { match_excerpt: { source: "content", text: "…发票已寄出" } });
  const refresh = (match_excerpt: ClipboardEntry["match_excerpt"]) =>
    reuseRows([old], [{ ...old, match_excerpt }])[0];
  expect(refresh({ source: "content", text: "…发票已寄出" })).toBe(old);
  expect(refresh({ source: "content", text: "…财务确认" }).match_excerpt?.text).toBe("…财务确认");
  expect(refresh({ source: "ocr", text: "…发票已寄出" })).not.toBe(old);
  expect(reuseRows([old], [entry(1)])[0].match_excerpt).toBeUndefined();
});

test("typing keeps the last filtered page until a different source or date is requested", () => {
  const filter = JSON.stringify({ sourceKey: "Notes", from: 1000 });
  const rows = [entry(1, { matched_copy: { source_app: "Notes", source_app_path: null, copied_at: 2000 } })];
  expect(pendingHistoryRows(rows, filter, filter, null)).toBe(rows);
  expect(pendingHistoryRows(rows, filter, filter, "text")).toEqual(rows);
  expect(pendingHistoryRows(rows, filter, filter, "image")).toEqual([]);
  expect(pendingHistoryRows(rows, filter, JSON.stringify({ sourceKey: "Notes", from: 3000 }), null)).toEqual([]);
  expect(pendingHistoryRows(rows, filter, JSON.stringify({ sourceKey: "Mail", from: 1000 }), null)).toEqual([]);
  expect(pendingHistoryRows(rows, filter, undefined, null)).toEqual([]);
  expect(pendingHistoryRows([entry(1)], undefined, filter, null)).toEqual([]);
});

test("reuse a filtered card only while the displayed source, path and copy time agree", () => {
  const copy: NonNullable<ClipboardEntry["matched_copy"]> = { source_app: "Notes", source_app_path: null, copied_at: 2000 };
  const old = entry(1, { matched_copy: copy });
  const reuse = (change: Partial<typeof copy>) => reuseRows([old], [{ ...old, matched_copy: { ...copy, ...change } }])[0];
  expect(reuse({})).toBe(old);
  expect(reuse({ copied_at: 2100 })).not.toBe(old);
  expect(reuse({ source_app: "备忘录" })).not.toBe(old);
  expect(reuse({ source_app_path: "/Applications/Notes.app" })).not.toBe(old);
  expect(reuseRows([old], [entry(1)])[0].matched_copy).toBeUndefined();
});

/** Loads pages until the end, the way scrolling does: offset = rows shown. */
const loadAll = (store: Store, shown: ClipboardEntry[]) => {
  let list = shown;
  for (let guard = 0; guard < 100 && store.hasMoreThan(list); guard++) {
    list = appendPage(list, store.page(list.length, PAGE));
  }
  return list;
};

describe("pagination offset", () => {
  test("a matching copy arriving during a filtered page read reloads its boundary and excludes unrelated copies", async () => {
    const db = new DatabaseSync(":memory:");
    try {
      db.exec(`CREATE TABLE copies(id INTEGER PRIMARY KEY, app TEXT, copied_at INTEGER);
        INSERT INTO copies VALUES(1,'Notes',101),(2,'Notes',102),(3,'Notes',103)`);
      const select = db.prepare("SELECT * FROM copies WHERE app=? ORDER BY copied_at DESC LIMIT ? OFFSET ?");
      const read = (offset: number, limit: number) => select.all("Notes", limit, offset).map((copy) =>
        entry(Number(copy.id), { matched_copy: { source_app: String(copy.app), copied_at: Number(copy.copied_at) } }));
      const initial = read(0, 2);
      const pending = readNextHistoryPage(initial, 2, async (offset, limit) => {
        await Promise.resolve();
        return read(offset, limit);
      });
      db.exec("INSERT INTO copies VALUES(4,'Notes',104),(5,'Safari',105)");
      const page = await pending;
      expect(ids(page.rows)).toEqual([4, 3, 2, 1]);
      expect(page.more).toBe(false);
    } finally {
      db.close();
    }
  });

  test("a committed deletion before the page response and a late event keep both SQLite pages exact", async () => {
    const db = new DatabaseSync(":memory:");
    try {
      db.exec(`CREATE TABLE history(id INTEGER PRIMARY KEY, created_at INTEGER, sort_at INTEGER, content TEXT, preview TEXT);
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<200)
        INSERT INTO history SELECT i, 1000+i, i/2, 'body ' || i, 'preview ' || i FROM n`);
      const select = (offset: number, limit: number) => db.prepare(
        "SELECT * FROM history ORDER BY sort_at DESC, id DESC LIMIT ? OFFSET ?"
      ).all(limit, offset).map(row => entry(Number(row.id), {
        created_at: Number(row.created_at), sort_at: Number(row.sort_at),
        content: String(row.content), preview: String(row.preview),
      }));
      const first = select(0, 80);
      const deleted = first.find(row => row.id === 190)!;
      const pending = readNextHistoryPage(first, 80, async (offset, limit) => {
        await Promise.resolve();
        return select(offset, limit);
      });
      db.exec("DELETE FROM history WHERE id = 190");
      const response = await pending;
      const afterEvent = removeIdentities(response.rows, [entryKey(deleted)]);
      expect(afterEvent.slice(0, 80)).toEqual(select(0, 80));
      expect(afterEvent.slice(80)).toEqual(select(80, 80));
      expect(response.more).toBe(true);
    } finally {
      db.close();
    }
  });

  test("undo admits subsequent copies of the restored entry and keeps an older deletion hidden", () => {
    const removed = removedEntries();
    const old = entryKey(entry(4, { created_at: 10 }));
    const current = entry(4, { created_at: 20 });
    removed.remember(old);
    removed.remember(entryKey(current));
    removed.forget([entryKey(current)]);
    const copy = { ...current, sort_at: 30 };
    expect(removed.has(entryKey(copy))).toBe(false);
    expect(removed.has(old)).toBe(true);
    expect(insertEntry([entry(5), current], copy, null, false)).toEqual([copy, entry(5)]);
  });

  test("an older session promotion can reuse a more recently deleted positive id", () => {
    const removed = removedEntries();
    const old = entry(7, { created_at: 30 });
    removed.remember(entryKey(old));
    const session = entry(-1, { created_at: 12 });
    const saved = { ...session, id: 7, is_pinned: true };
    expect(removed.has(entryKey(saved))).toBe(false);
    const promoted = promoteEntry([old, session, entry(1)], entryKey(session), saved, null, true);
    expect(removeIdentities(promoted, [entryKey(old)])).toEqual([saved, entry(1)]);
    expect(removed.has(entryKey(old))).toBe(true);
  });
  test("session pinning replaces the old identity in one update with the saved pinned row", () => {
    const session = entry(-1, { created_at: 10, sort_at: 40 });
    const pinned = entry(4, { created_at: 10, is_pinned: true, pinned_order: 2, sort_at: 41 });
    const next = promoteEntry([session, entry(3)], entryKey(session), pinned, null, true);
    expect(next).toEqual([pinned, entry(3)]);
    expect(next[0]).toBe(pinned);
  });

  test("an older removal or update cannot damage a SQLite ID that was reused", () => {
    const deleted = entry(2, { created_at: 9 });
    const current = entry(2, { created_at: 10, content: "New copy" });
    const rows = [current, entry(1)];
    expect(removeIdentities(rows, [entryKey(deleted)])).toBe(rows);
    expect(insertEntry(rows, deleted, null, false)).toBe(rows);
    expect(removeIdentities(rows, [entryKey(current)])).toEqual([entry(1)]);
  });

  test("a failed delete restores the original boundary row without replacing a reused identity", () => {
    const last = entry(2);
    const loaded = [entry(3), last];
    const remaining = removeIdentities(loaded, [entryKey(last)]);
    expect(restoreDeletedEntry(remaining, entryKey(last), last, null, true, last)).toEqual(loaded);
    const reused = entry(2, { created_at: 4, sort_at: 4 });
    const updated = insertEntry(remaining, reused, null, true);
    expect(restoreDeletedEntry(updated, entryKey(last), last, null, true, last)).toBe(updated);
  });

  test("an unpinned entry is left for its later page when earlier rows still fill the loaded range", () => {
    const pinned = entry(9, { created_at: 1, is_pinned: true, pinned_order: 10 });
    const loaded = [pinned, entry(8), entry(7), entry(6)];
    const unpinned = { ...pinned, sort_at: 5, is_pinned: false };
    expect(ids(insertEntry(loaded, unpinned, null, true))).toEqual([8, 7, 6]);
  });

  test("a bulk refresh only swaps out row objects whose values changed", () => {
    const old = entry(2);
    const next = { ...old };
    const changed = entry(1, { preview: "New preview" });
    const refreshed = reuseRows([old, entry(1)], [next, changed]);
    expect(refreshed[0]).toBe(old);
    expect(refreshed[1]).toBe(changed);
  });

  test("new copies shown at the top keep the next page from repeating a row", () => {
    const store = new Store(30);
    let list = store.page(0, PAGE);
    for (const id of [31, 32]) {
      store.add(entry(id));
      list = insertEntry(list, entry(id), null, true);
    }
    expect(ids(loadAll(store, list))).toEqual(ids(store.rows));
  });

  test("auto-deleted rows keep the next page from skipping one", () => {
    const store = new Store(30);
    let list = store.page(0, PAGE);
    for (const id of [30, 25, 21]) {
      store.remove(id);
      list = removeEntries(list, [id]);
    }
    expect(list).toHaveLength(PAGE - 3);
    expect(ids(loadAll(store, list))).toEqual(ids(store.rows));
  });

  test("an entry changed beyond the loaded rows waits for its page", () => {
    const store = new Store(30);
    let list = store.page(0, PAGE);
    // Row 3 (page 3) got its picture updated: still sorts after everything loaded.
    const changed = entry(3, { preview: "updated" });
    store.add(changed);
    list = insertEntry(list, changed, null, true);
    expect(list).toHaveLength(PAGE);
    expect(ids(loadAll(store, list))).toEqual(ids(store.rows));
    // With everything loaded there is no later page: it goes at the end.
    expect(ids(insertEntry(store.page(0, 3), entry(1), null, false))).toEqual([30, 29, 28, 1]);
  });

  test("a loaded entry that now sorts past the loaded rows leaves them", () => {
    const store = new Store(30);
    let list = store.page(0, PAGE);
    const unpinnedOld = entry(25, { sort_at: 2 });
    store.add(unpinnedOld);
    list = insertEntry(list, unpinnedOld, null, true);
    expect(ids(loadAll(store, list))).toEqual(ids(store.rows));
  });

  test("an entry outside the tab only leaves the list", () => {
    const list = [entry(3), entry(2), entry(1)];
    expect(ids(insertEntry(list, entry(4, { content_type: "image" }), "text", true))).toEqual([3, 2, 1]);
    expect(ids(insertEntry(list, entry(2, { content_type: "image" }), "text", true))).toEqual([3, 1]);
    // Rich text belongs to the 文本 tab.
    expect(ids(insertEntry(list, entry(4, { content_type: "rich_text" }), "text", true))).toEqual([4, 3, 2, 1]);
  });

  test("new copies go below the pins", () => {
    const pinned = entry(1, { is_pinned: true, pinned_order: 1 });
    expect(ids(insertEntry([pinned, entry(5)], entry(9), null, true))).toEqual([1, 9, 5]);
  });

  test("a refresh reloads everything shown, past 1000 rows too", () => {
    expect(refreshCount(1040, 80)).toBe(1040);
    expect(refreshCount(12, 80)).toBe(80);
  });

  test("removing nothing keeps the same list", () => {
    const list = [entry(1)];
    expect(removeEntries(list, [7])).toBe(list);
  });
});
