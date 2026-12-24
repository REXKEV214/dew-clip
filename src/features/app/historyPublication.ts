import type { ClipboardEntry } from "../../shared/types";
import { entryKey, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import type { HistoryFilter } from "./historyFilter";
import { insertEntry, promoteEntry, removedEntries, removeIdentities } from "./historyList";

export interface HistoryPage {
  rows: ClipboardEntry[];
  hasMore: boolean;
  loading: boolean;
  settledQuery: string | null;
  settledFilter?: string;
}

export const EMPTY_HISTORY: HistoryPage = {
  rows: [], hasMore: false, loading: false, settledQuery: null,
};

/** The current rows also supply pagination offsets while React is suspended. */
export function createHistoryPublication(canPublish: () => boolean, publish: (page: HistoryPage) => void) {
  const removed = removedEntries();
  let current = EMPTY_HISTORY;
  let published = current;
  let refreshPending = false;
  let queryRevision = 0;
  let rowsRevision = 0;
  let firstPageRequest: number | null = null;

  const flush = () => {
    if (!canPublish() || published === current || refreshPending) return;
    published = current;
    publish(current);
  };

  return {
    removed,
    get current() { return current; },
    get refreshPending() { return refreshPending; },
    get queryRevision() { return queryRevision; },
    get rowsRevision() { return rowsRevision; },
    get queryInFlight() { return firstPageRequest === queryRevision; },
    isCurrentQueryPublished(page: HistoryPage, query: string) {
      return !refreshPending && current === page && page.settledQuery === query;
    },
    async readFirstPage(revision: number, attempts: number, read: () => Promise<ClipboardEntry[]>) {
      for (let attempt = 0; attempt < attempts; attempt++) {
        const before = rowsRevision;
        const rows = await read();
        if (revision !== queryRevision) return null;
        if (before === rowsRevision) return rows;
      }
      throw new Error("History changed during each first-page request");
    },
    startQuery() {
      firstPageRequest = ++queryRevision;
      return queryRevision;
    },
    endQuery(revision: number) {
      if (firstPageRequest === revision) firstPageRequest = null;
    },
    queryFailed(revision: number) {
      if (revision === queryRevision) refreshPending = true;
    },
    deferRefresh() {
      refreshPending = true;
      // A reply from before the hidden change cannot replace the staged rows.
      queryRevision++;
    },
    update(changes: Partial<HistoryPage>) {
      current = { ...current, ...changes };
      flush();
    },
    updateRows(rows: ClipboardEntry[], hasMore = current.hasMore) {
      rowsRevision++;
      if (rows !== current.rows || hasMore !== current.hasMore) {
        current = { ...current, rows, hasMore };
        flush();
      }
    },
    applyTargetedRows(rows: ClipboardEntry[] | undefined, retry: () => void) {
      if (rows) {
        if (!canPublish() && this.queryInFlight) this.deferRefresh();
        this.updateRows(rows);
      }
      if (refreshPending && canPublish() && !this.queryInFlight) retry();
    },
    applyClipboardUpdate(entry: ClipboardEntry, previous: EntryKey | undefined,
      view: { term: string; filter?: HistoryFilter; typeFilter: TypeFilter | null }, retry: () => void) {
      if (previous) removed.remember(previous);
      // 更新事件不含当前搜索的片段和筛选命中的复制，等新查询整页返回后一起替换。
      if (view.term || view.filter) {
        retry();
        return;
      }
      const { rows, hasMore } = current;
      if (removed.has(entryKey(entry))) {
        this.applyTargetedRows(previous ? removeIdentities(rows, [previous]) : undefined, retry);
      } else {
        const next = previous ? promoteEntry(rows, previous, entry, view.typeFilter, hasMore)
          : insertEntry(rows, entry, view.typeFilter, hasMore);
        this.applyTargetedRows(next, retry);
      }
    },
    replaceQuery(revision: number, changes: Omit<HistoryPage, "loading">) {
      if (revision !== queryRevision) return false;
      rowsRevision++;
      refreshPending = false;
      current = { ...current, ...changes };
      flush();
      return true;
    },
    flush,
  };
}
