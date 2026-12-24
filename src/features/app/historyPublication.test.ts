import { expect, test } from "vitest";
import type { ClipboardEntry } from "../../shared/types";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { appendPage, insertEntry, removeIdentities } from "./historyList";
import { createHistoryPublication, type HistoryPage } from "./historyPublication";

const row = (id: number): ClipboardEntry => ({
  id, content_type: "text", content: `note ${id}`, timestamp: id,
  source_app: "Notes", preview: `note ${id}`, is_pinned: false,
});

function receivePage(history: ReturnType<typeof createHistoryPublication>, page: Omit<HistoryPage, "loading">) {
  const revision = history.startQuery();
  history.replaceQuery(revision, page);
  history.endQuery(revision);
}

test("pinning, pasting and copying wait for fresh search excerpts instead of publishing the event preview", () => {
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => true, page => renders.push(page));
  const entry = row(3);
  const hit = { ...entry, match_excerpt: { source: "content" as const, text: "…发票已寄出" } };
  receivePage(history, { rows: [hit], hasMore: false, settledQuery: "发票" });
  const view = { term: "发票", typeFilter: null };
  const refresh = () => history.startQuery();
  for (const event of [{ ...entry, is_pinned: true }, { ...entry, timestamp: 4 }, { ...entry, source_app: "Mail" }]) {
    history.applyClipboardUpdate(event, undefined, view, refresh);
    expect(history.queryInFlight).toBe(true);
    expect(history.current.rows[0]).toBe(hit);
  }
  expect(renders).toHaveLength(1);
  const current = history.queryRevision;
  expect(history.replaceQuery(current - 1, { rows: [entry], hasMore: false, settledQuery: "发票" })).toBe(false);
  expect(history.replaceQuery(current, { rows: [{ ...hit, is_pinned: true }], hasMore: false, settledQuery: "发票" })).toBe(true);
  expect(renders.map(page => page.rows[0].match_excerpt?.text)).toEqual(["…发票已寄出", "…发票已寄出"]);
  history.endQuery(current);
  history.applyClipboardUpdate(row(4), undefined, { ...view, term: "", filter: { sourceKey: "Notes" } }, refresh);
  expect(renders).toHaveLength(2);
  expect(history.queryInFlight).toBe(true);
});

test("repeated row changes bound the first-page read and a subsequent retry can publish", async () => {
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => true, page => renders.push(page));
  const revision = history.startQuery();
  let reads = 0;
  await expect(history.readFirstPage(revision, 3, async () => {
    const rows = history.current.rows;
    history.updateRows(insertEntry(rows, row(++reads), null, false));
    return rows;
  })).rejects.toThrow("History changed");
  expect(reads).toBe(3);
  history.queryFailed(revision);
  history.endQuery(revision);
  const retry = history.startQuery();
  const rows = await history.readFirstPage(retry, 3, async () => history.current.rows);
  expect(rows?.map(entry => entry.id)).toEqual([3, 2, 1]);
  expect(history.replaceQuery(retry, { rows: rows!, settledQuery: "", hasMore: false })).toBe(true);
  expect(history.refreshPending).toBe(false);
});

test("a failed deferred query stays pending through the next show until a successful response", () => {
  let visible = true;
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => visible, (page) => renders.push(page));
  receivePage(history, { rows: [row(1)], hasMore: false, settledQuery: "" });
  visible = false;
  history.deferRefresh();
  visible = true;
  const failed = history.startQuery();
  history.queryFailed(failed);
  history.endQuery(failed);
  visible = false;
  history.flush();
  visible = true;
  history.flush();
  expect(history.refreshPending).toBe(true);
  expect(renders).toHaveLength(1);
  receivePage(history, { rows: [row(2)], hasMore: false, settledQuery: "" });
  expect(history.refreshPending).toBe(false);
  expect(renders.map(p => p.rows[0].id)).toEqual([1, 2]);
});

test("while visible, targeted events retry a failed refresh once and publish its result", () => {
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => true, page => renders.push(page));
  receivePage(history, { rows: [row(1)], hasMore: false, settledQuery: "" });
  const failed = history.startQuery();
  history.queryFailed(failed);
  history.endQuery(failed);
  const requests: number[] = [];
  for (const id of [2, 3]) {
    history.applyTargetedRows(insertEntry(history.current.rows, row(id), null, false),
      () => requests.push(history.startQuery()));
  }
  expect(requests).toHaveLength(1);
  expect(history.refreshPending).toBe(true);
  expect(renders).toHaveLength(1);
  history.replaceQuery(requests[0], { rows: [row(3), row(2), row(1)], hasMore: false, settledQuery: "" });
  history.endQuery(requests[0]);
  expect(renders.map(page => page.rows.map(entry => entry.id))).toEqual([[1], [3, 2, 1]]);
  expect(history.refreshPending).toBe(false);
});

test("hidden inserts and removals maintain the page offset and publish once on resuming", () => {
  let visible = true;
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => visible, (page) => renders.push(page));
  receivePage(history, { rows: [row(3), row(2)], hasMore: true, settledQuery: "" });
  visible = false;
  history.updateRows(insertEntry(history.current.rows, row(4), null, history.current.hasMore));
  history.updateRows(removeIdentities(history.current.rows, [entryKey(row(2)), entryKey(row(3))]));
  expect(history.current.rows.map(({ id }) => id)).toEqual([4]);
  expect(renders).toHaveLength(1);

  visible = true;
  history.flush();
  history.flush();
  expect(renders.map(({ rows }) => rows.map(({ id }) => id))).toEqual([[3, 2], [4]]);
  history.updateRows(insertEntry(history.current.rows, row(5), null, true));
  expect(renders.at(-1)?.rows.map(({ id }) => id)).toEqual([5, 4]);
});

test("a first page that arrives during silent startup is published on the first show", () => {
  let visible = false;
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => visible, (page) => renders.push(page));
  receivePage(history, { rows: [row(3)], hasMore: false, settledQuery: "" });
  expect(renders).toHaveLength(0);
  visible = true;
  history.flush();
  expect(renders).toEqual([{ rows: [row(3)], hasMore: false, settledQuery: "", loading: false }]);
});

test("a deferred reload publishes just the replacement query, even after changing tabs", () => {
  let visible = true;
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => visible, (page) => renders.push(page));
  receivePage(history, { rows: [row(3)], hasMore: false, settledQuery: "text" });
  visible = false;
  history.deferRefresh();
  history.update({ rows: [row(4), row(3)] });
  history.deferRefresh();
  visible = true;
  history.flush();
  expect(renders).toHaveLength(1);
  expect(history.refreshPending).toBe(true);
  expect(history.isCurrentQueryPublished(renders[0], "text")).toBe(false);
  expect(history.isCurrentQueryPublished(renders[0], "")).toBe(false);
  receivePage(history, { rows: [row(5)], hasMore: false, settledQuery: "" });
  expect(renders.map(({ rows }) => rows.map(({ id }) => id))).toEqual([[3], [5]]);
  expect(history.refreshPending).toBe(false);
  expect(history.isCurrentQueryPublished(renders[1], "")).toBe(true);
  expect(history.isCurrentQueryPublished(renders[1], "text")).toBe(false);
});

test("a reply invalidated while hidden cannot overwrite the staged rows or finish the new query", () => {
  let visible = true;
  const renders: HistoryPage[] = [];
  const history = createHistoryPublication(() => visible, (page) => renders.push(page));
  const oldQuery = { rows: [row(3)], hasMore: true, settledQuery: "" };
  receivePage(history, oldQuery);
  const oldRequest = history.startQuery();
  visible = false;
  history.deferRefresh();
  history.update({ rows: [row(4), row(3)] });
  visible = true;
  const newRequest = history.startQuery();

  expect(history.replaceQuery(oldRequest, oldQuery)).toBe(false);
  history.endQuery(oldRequest);
  expect(history.queryInFlight).toBe(true);
  expect(history.current.rows.map(({ id }) => id)).toEqual([4, 3]);
  expect(renders).toHaveLength(1);

  expect(history.replaceQuery(newRequest, { ...oldQuery, rows: history.current.rows })).toBe(true);
  expect(renders).toHaveLength(2);
});

test("an addition or removal invalidates a pending offset, even for an unloaded row", () => {
  const history = createHistoryPublication(() => true, () => {});
  receivePage(history, { rows: [row(5), row(4)], hasMore: true, settledQuery: "" });
  const initialRevision = history.rowsRevision;
  expect(history.current.rows).toHaveLength(2);

  history.updateRows(insertEntry(history.current.rows, row(6), null, true));
  expect(history.rowsRevision).not.toBe(initialRevision);
  expect(history.current.rows).toHaveLength(3);
  const nextRevision = history.rowsRevision;

  history.updateRows(removeIdentities(history.current.rows, [entryKey(row(4)), entryKey(row(3))]));
  expect(history.rowsRevision).not.toBe(nextRevision);
  expect(history.current.rows).toHaveLength(2);
  const previous = history.current.rows;
  const retryRevision = history.rowsRevision;

  history.updateRows(removeIdentities(previous, [entryKey(row(1))]));
  expect(history.rowsRevision).not.toBe(retryRevision);
  expect(history.current.rows).toBe(previous);
  history.updateRows(appendPage(history.current.rows, [row(2)]), false);
  expect(history.current.rows).toEqual([row(6), row(5), row(2)]);
});
