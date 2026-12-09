import type { ClipboardEntry } from "../../shared/types";

export interface HistoryPage {
  rows: ClipboardEntry[];
  hasMore: boolean;
  loading: boolean;
  settledQuery: string | null;
}

export const EMPTY_HISTORY: HistoryPage = {
  rows: [], hasMore: false, loading: false, settledQuery: null,
};

/** The current rows also supply pagination offsets while React is suspended. */
export function createHistoryPublication(canPublish: () => boolean, publish: (page: HistoryPage) => void) {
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
