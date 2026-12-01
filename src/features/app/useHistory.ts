import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ClipboardEntry } from "../../shared/types";
import { entryKey, entryMatchesType, isEntry, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { setBounded } from "../../shared/lib/boundedCache";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import { appendPage, compareEntries, insertEntry, promoteEntry, refreshCount, removeIdentities, restoreDeletedEntry, reuseRows } from "./historyList";
import { createHistoryPublication, EMPTY_HISTORY } from "./historyPublication";

const PAGE_SIZE = 80;
const SEARCH_LIMIT = 300;
/** A page whose offset went stale while loading is asked for again, this often at most. */
const MAX_PAGE_ATTEMPTS = 3;

/** The list on screen follows the applied search term and type filter. */
export const useHistory = (
  search: string,
  typeFilter: TypeFilter | null,
  canPublish: () => boolean,
  visibilityRevision: number,
  longHidden: boolean,
) => {
  const [page, setPage] = useState(EMPTY_HISTORY);
  const [publication] = useState(() => createHistoryPublication(canPublish, setPage));
  const removed = useRef(new Map<number, number>());
  const optimisticDeletes = useRef(0);
  const seenVisibility = useRef(0);
  const term = search.trim();
  const query = `${typeFilter ?? ""}\u0000${term}`;
  const queryRef = useRef(query);
  queryRef.current = query;
  const requestedQuery = useRef<string | null>(null);

  const fetchFirstPage = useCallback(
    async (keepLoaded = false) => {
      if (!isTauriRuntime()) return;
      const revision = publication.startQuery();
      try {
        if (term) {
          // One more than shown tells whether the results were cut off.
          const found = await invoke<ClipboardEntry[]>("search_clipboard_history", {
            searchTerm: term,
            limit: SEARCH_LIMIT + 1,
            contentType: typeFilter ?? undefined,
          });
          if (query === queryRef.current) publication.replaceQuery(revision, {
            rows: reuseRows(publication.current.rows, found.slice(0, SEARCH_LIMIT).sort(compareEntries)),
            hasMore: found.length > SEARCH_LIMIT,
            settledQuery: query,
          });
        } else {
          const count = keepLoaded ? refreshCount(publication.current.rows.length, PAGE_SIZE) : PAGE_SIZE;
          while (query === queryRef.current && revision === publication.queryRevision) {
            const rowsRevision = publication.rowsRevision;
            const found = await invoke<ClipboardEntry[]>("get_clipboard_history", {
              limit: count + 1,
              offset: 0,
              contentType: typeFilter ?? undefined,
            });
            if (query !== queryRef.current || revision !== publication.queryRevision) return;
            if (rowsRevision !== publication.rowsRevision) continue;
            publication.replaceQuery(revision, {
              rows: reuseRows(publication.current.rows, found.slice(0, count)),
              hasMore: found.length > count,
              settledQuery: query,
            });
            return;
          }
        }
      } catch (error) {
        if (revision === publication.queryRevision && query === queryRef.current && canPublish()) {
          publication.finishFailedRefresh();
        }
        console.error("History failed to load", error);
      } finally {
        publication.endQuery(revision);
      }
    },
    [canPublish, publication, query, term, typeFilter]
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
    if (!canPublish() || term || loading || !hasMore || settledQuery !== query ||
        publication.refreshPending || publication.queryInFlight || optimisticDeletes.current) return;
    publication.update({ loading: true });
    try {
      for (let attempt = 0; attempt < MAX_PAGE_ATTEMPTS; attempt++) {
        const revision = publication.queryRevision;
        const rowsRevision = publication.rowsRevision;
        const rows = await invoke<ClipboardEntry[]>("get_clipboard_history", {
          limit: PAGE_SIZE + 1,
          offset: publication.current.rows.length,
          contentType: typeFilter ?? undefined,
        });
        if (revision !== publication.queryRevision || query !== queryRef.current || optimisticDeletes.current) return;
        // A copy or deletion landed while the page loaded: the backend may
        // have counted it or not, so the offset is asked for again.
        if (rowsRevision !== publication.rowsRevision) {
          if (!canPublish()) return;
          continue;
        }
        const more = rows.length > PAGE_SIZE;
        publication.updateRows(appendPage(publication.current.rows, rows.slice(0, PAGE_SIZE)), more);
        return;
      }
    } catch (error) {
      console.error("History failed to load", error);
    } finally {
      publication.update({ loading: false });
    }
  }, [canPublish, publication, query, term, typeFilter]);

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
      await invoke("delete_clipboard_entry", { ...identity });
    } catch (error) {
      if (wasLoaded && queryRef.current === settledQuery) {
        if (term) {
          await refetch(true);
        } else {
          try {
            const entry = await invoke<ClipboardEntry | null>("get_clipboard_list_entry", { ...identity });
            const current = publication.current;
            if (entry && queryRef.current === settledQuery && current.settledQuery === settledQuery &&
                (removed.current.get(identity.id) ?? -1) < identity.createdAt) {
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
  }, [loadMore, publication, refetch, removeItems, term, typeFilter, updateRows]);

  useEffect(() => {
    if (page.hasMore && page.rows.length === 0) void loadMore();
  }, [loadMore, page.hasMore, page.rows.length, visibilityRevision]);

  const fetchRef = useRef(refetch);
  fetchRef.current = refetch;
  const termRef = useRef(term);
  termRef.current = term;
  const filterRef = useRef(typeFilter);
  filterRef.current = typeFilter;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const rememberRemoval = ({ id, createdAt }: EntryKey) => {
      setBounded(removed.current, id, Math.max(removed.current.get(id) ?? -1, createdAt), 5000);
    };
    const applyEntry = (entry: ClipboardEntry, previous?: EntryKey) => {
      if (previous) rememberRemoval(previous);
      if (termRef.current) {
        void fetchRef.current(true);
        return;
      }
      const { rows, hasMore } = publication.current;
      const identity = entryKey(entry);
      if ((removed.current.get(identity.id) ?? -1) >= identity.createdAt) return;
      updateRows(previous ? promoteEntry(rows, previous, entry, filterRef.current, hasMore)
        : insertEntry(rows, entry, filterRef.current, hasMore));
    };
    const subscriptions = [
      listen<ClipboardEntry>("clipboard-updated", ({ payload }) => applyEntry(payload)),
      listen<{ previous: EntryKey; entry: ClipboardEntry }>("clipboard-promoted", ({ payload }) =>
        applyEntry(payload.entry, payload.previous)),
      listen<EntryKey>("clipboard-removed", ({ payload }) => {
        rememberRemoval(payload);
        if (termRef.current) {
          void fetchRef.current(true);
          return;
        }
        updateRows(removeIdentities(publication.current.rows, [payload]));
      }),
      listen("clipboard-changed", () => void fetchRef.current(true)),
      // A searched word may be in an image that has only now been read.
      listen("clipboard-ocr-ready", () => {
        if (termRef.current) void fetchRef.current(true);
      }),
    ];
    return () => {
      subscriptions.forEach((subscription) => void subscription.then((off) => off()));
    };
  }, [publication, updateRows]);

  // Already in display order; this only hides the previous tab's rows until
  // the new tab's first page arrives.
  const visible = useMemo(
    () => (typeFilter ? page.rows.filter((item) => entryMatchesType(item.content_type, typeFilter)) : page.rows),
    [page.rows, typeFilter]
  );

  return {
    items: visible,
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
