import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ClipboardEntry } from "../../shared/types";
import { entryKey, entryMatchesType, isEntry, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import { insertEntry, promoteEntry, readNextHistoryPage, refreshCount, removedEntries, removeIdentities, restoreDeletedEntry, reuseRows } from "./historyList";
import { createHistoryPublication, EMPTY_HISTORY } from "./historyPublication";
import type { PendingHistoryDeletion } from "./HistoryUndo";
import type { HistoryFilter } from "./historyFilter";

const PAGE_SIZE = 80;
/** A page whose offset went stale while loading is asked for again, this often at most. */
const MAX_PAGE_ATTEMPTS = 3;

/** The list on screen follows the applied search term and filters. */
export const useHistory = (
  search: string,
  typeFilter: TypeFilter | null,
  canPublish: () => boolean,
  visibilityRevision: number,
  longHidden: boolean,
  filter?: HistoryFilter,
) => {
  const [failedQuery, setFailedQuery] = useState<string | null>(null);
  const [page, setPage] = useState(EMPTY_HISTORY);
  const [publication] = useState(() => createHistoryPublication(canPublish, setPage));
  const [removed] = useState(removedEntries);
  const optimisticDeletes = useRef(0);
  const seenVisibility = useRef(0);
  const term = search.trim();
  const query = JSON.stringify([typeFilter, term, filter]);
  const queryRef = useRef(query);
  queryRef.current = query;
  const requestedQuery = useRef<string | null>(null);
  const readPage = useCallback((offset: number, limit: number) =>
    invoke<ClipboardEntry[]>(term ? "search_clipboard_history" : "get_clipboard_history", {
      offset, limit, contentType: typeFilter ?? undefined, filter, ...(term && { searchTerm: term }),
    }), [term, typeFilter, filter]);

  const fetchFirstPage = useCallback(
    async (keepLoaded = false) => {
      if (!isTauriRuntime()) return;
      const revision = publication.startQuery();
      setFailedQuery(null);
      try {
        const count = keepLoaded ? refreshCount(publication.current.rows.length, PAGE_SIZE) : PAGE_SIZE;
        const found = await publication.readFirstPage(revision, MAX_PAGE_ATTEMPTS, () => readPage(0, count + 1));
        if (!found || query !== queryRef.current) return;
        publication.replaceQuery(revision, {
          rows: reuseRows(publication.current.rows, found.slice(0, count)),
          hasMore: found.length > count,
          settledQuery: query,
        });
      } catch (error) {
        if (query !== queryRef.current || revision !== publication.queryRevision) return;
        setFailedQuery(query);
        publication.queryFailed(revision);
        console.error("History failed to load", error);
      } finally {
        publication.endQuery(revision);
      }
    },
    [publication, query, readPage]
  );

  const refetch = useCallback(
    async (keepLoaded = false) => {
      if (!canPublish()) {
        publication.deferRefresh();
        return;
      }
      await fetchFirstPage(keepLoaded);
    },
    [canPublish, fetchFirstPage, publication]
  );

  const updateRows = useCallback((rows: ClipboardEntry[]) => {
    if (!canPublish() && publication.queryInFlight) publication.deferRefresh();
    publication.updateRows(rows);
  }, [canPublish, publication]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const resumed = seenVisibility.current !== visibilityRevision;
    seenVisibility.current = visibilityRevision;
    // The show-time filter reset and visibility revision are batched. A new
    // query replaces the deferred refresh, so we don't reload the old filter.
    if (requestedQuery.current !== query) {
      requestedQuery.current = query;
      void fetchFirstPage();
    } else if (resumed && longHidden && !term && publication.current.rows.length > PAGE_SIZE) {
      void fetchFirstPage();
    } else if (canPublish()) {
      const sameQuery = publication.current.settledQuery === query;
      if (sameQuery && !publication.refreshPending) publication.flush();
      else if (!publication.queryInFlight) void fetchFirstPage(sameQuery);
    }
  }, [canPublish, fetchFirstPage, longHidden, publication, query, term, visibilityRevision]);

  const loadMore = useCallback(async () => {
    const { loading, hasMore, settledQuery } = publication.current;
    if (!canPublish() || loading || !hasMore || settledQuery !== query ||
        publication.refreshPending || publication.queryInFlight || optimisticDeletes.current) return;
    publication.update({ loading: true });
    try {
      for (let attempt = 0; attempt < MAX_PAGE_ATTEMPTS; attempt++) {
        const revision = publication.queryRevision;
        const rowsRevision = publication.rowsRevision;
        const { rows, more } = await readNextHistoryPage(publication.current.rows, PAGE_SIZE,
          readPage);
        if (revision !== publication.queryRevision || query !== queryRef.current || optimisticDeletes.current) return;
        // A copy or deletion landed while the page loaded: the backend may
        // have counted it or not, so the offset is asked for again.
        if (rowsRevision !== publication.rowsRevision) {
          if (!canPublish()) return;
          continue;
        }
        publication.updateRows(rows, more);
        return;
      }
    } catch (error) {
      console.error("History failed to load", error);
    } finally {
      publication.update({ loading: false });
    }
  }, [canPublish, publication, query, readPage]);

  /** Rows removed here (an optimistic delete) leave the next page's offset right. */
  const removeItems = useCallback(
    (entries: EntryKey[]) => {
      updateRows(removeIdentities(publication.current.rows, entries));
    },
    [publication, updateRows]
  );

  const deleteOne = useCallback(async (item: ClipboardEntry) => {
    const identity = entryKey(item);
    const { rows, settledQuery } = publication.current;
    const boundary = rows[rows.length - 1];
    const wasLoaded = rows.some((row) => isEntry(row, identity));
    optimisticDeletes.current += 1;
    removeItems([identity]);
    try {
      return await invoke<PendingHistoryDeletion | null>("delete_clipboard_entry", { ...identity, isPinned: item.is_pinned });
    } catch (error) {
      if (wasLoaded && queryRef.current === settledQuery) {
        if (term || filter) {
          await refetch(true);
        } else {
          try {
            const entry = await invoke<ClipboardEntry | null>("get_clipboard_list_entry", { ...identity });
            const current = publication.current;
            if (entry && queryRef.current === settledQuery && current.settledQuery === settledQuery &&
                !removed.has(identity)) {
              updateRows(restoreDeletedEntry(current.rows, identity, entry, typeFilter, current.hasMore, boundary));
            }
          } catch (restoreError) {
            console.error("History could not verify the entry after a failed deletion", restoreError);
          }
        }
      }
      throw error;
    } finally {
      optimisticDeletes.current -= 1;
      if (publication.current.rows.length === 0) void loadMore();
    }
  }, [loadMore, publication, refetch, removed, removeItems, term, typeFilter, filter, updateRows]);

  useEffect(() => {
    if (page.hasMore && page.rows.length === 0) void loadMore();
  }, [loadMore, page.hasMore, page.rows.length, visibilityRevision]);

  const fetchRef = useRef(refetch);
  fetchRef.current = refetch;
  const termRef = useRef(term);
  termRef.current = term;
  const needsQuery = useRef(false);
  needsQuery.current = Boolean(term || filter);
  const filterRef = useRef(typeFilter);
  filterRef.current = typeFilter;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const retry = () => void fetchRef.current(true);
    let ocrTimer: number | undefined;
    const applyEntry = (entry: ClipboardEntry, previous?: EntryKey) => {
      if (previous) removed.remember(previous);
      if (needsQuery.current) {
        void fetchRef.current(true);
        return;
      }
      const { rows, hasMore } = publication.current;
      const identity = entryKey(entry);
      if (removed.has(identity)) {
        publication.applyTargetedRows(previous ? removeIdentities(rows, [previous]) : undefined, retry);
      } else {
        const next = previous ? promoteEntry(rows, previous, entry, filterRef.current, hasMore)
          : insertEntry(rows, entry, filterRef.current, hasMore);
        publication.applyTargetedRows(next, retry);
      }
    };
    const subscriptions = [
      listen<ClipboardEntry>("clipboard-updated", ({ payload }) => applyEntry(payload)),
      listen<{ previous: EntryKey; entry: ClipboardEntry }>("clipboard-promoted", ({ payload }) =>
        applyEntry(payload.entry, payload.previous)),
      listen<EntryKey>("clipboard-removed", ({ payload }) => {
        removed.remember(payload);
        if (needsQuery.current) {
          void fetchRef.current(true);
          return;
        }
        publication.applyTargetedRows(removeIdentities(publication.current.rows, [payload]), retry);
      }),
      listen<EntryKey[]>("clipboard-restored", ({ payload }) => {
        removed.forget(payload);
        void fetchRef.current(true);
      }),
      listen("clipboard-changed", () => void fetchRef.current(true)),
      // A searched word may be in an image that has only now been read.
      listen("clipboard-ocr-ready", () => {
        if (!termRef.current || (filterRef.current && filterRef.current !== "image") || ocrTimer !== undefined) return;
        ocrTimer = window.setTimeout(() => {
          ocrTimer = undefined;
          if (termRef.current && (!filterRef.current || filterRef.current === "image")) retry();
        }, 150);
      }),
    ];
    return () => {
      window.clearTimeout(ocrTimer);
      subscriptions.forEach((subscription) => void subscription.then((off) => off()));
    };
  }, [publication, removed]);

  const visible = useMemo(() => {
    if (page.settledQuery === query) return page.rows;
    // Only the backend knows which copy to display after a filter change.
    if (filter || page.rows[0]?.matched_copy) return [];
    return typeFilter ? page.rows.filter((item) => entryMatchesType(item.content_type, typeFilter)) : page.rows;
  }, [filter, page.rows, page.settledQuery, query, typeFilter]);

  return {
    query,
    items: visible,
    loadFailed: failedQuery === query,
    hasMore: page.hasMore,
    loading: page.loading,
    loaded: page.settledQuery !== null,
    /** The list shows the finished result of the current search and tab. */
    settled: page.settledQuery === query,
    readyForViewport: publication.isCurrentQueryPublished(page, query),
    loadMore,
    refetch,
    removeItems,
    deleteOne,
  };
};
