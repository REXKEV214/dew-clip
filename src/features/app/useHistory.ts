import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ClipboardEntry } from "../../shared/types";
import { entryMatchesType, isEntry, type EntryKey, type TypeFilter } from "../../shared/lib/clipboardTypes";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import { appendPage, compareEntries, insertEntry, refreshCount, removeEntries } from "./historyList";
import { createHistoryPublication, EMPTY_HISTORY } from "./historyPublication";

const PAGE_SIZE = 80;
const SEARCH_LIMIT = 300;
/** A page whose offset went stale while loading is asked for again, this often at most. */
const MAX_PAGE_ATTEMPTS = 3;

/** The list on screen follows the applied search term and type filter. */
export const useHistory = (
  search: string,
  typeFilter: TypeFilter | null,
  ready: boolean,
  canPublish: () => boolean,
  visibilityRevision: number,
) => {
  const [page, setPage] = useState(EMPTY_HISTORY);
  const [publication] = useState(() => createHistoryPublication(canPublish, setPage));
  /** Bumped by every change to the loaded rows, so a page loaded across one is retried. */
  const mutationRef = useRef(0);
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
        let rows: ClipboardEntry[];
        let hasMore: boolean;
        if (term) {
          // One more than shown tells whether the results were cut off.
          const found = await invoke<ClipboardEntry[]>("search_clipboard_history", {
            searchTerm: term,
            limit: SEARCH_LIMIT + 1,
            contentType: typeFilter ?? undefined,
          });
          rows = found.slice(0, SEARCH_LIMIT).sort(compareEntries);
          hasMore = found.length > SEARCH_LIMIT;
        } else {
          const count = keepLoaded ? refreshCount(publication.current.rows.length, PAGE_SIZE) : PAGE_SIZE;
          const found = await invoke<ClipboardEntry[]>("get_clipboard_history", {
            limit: count + 1,
            offset: 0,
            contentType: typeFilter ?? undefined,
          });
          hasMore = found.length > count;
          rows = hasMore ? found.slice(0, count) : found;
        }
        if (query === queryRef.current && publication.replaceQuery(revision, { rows, hasMore, settledQuery: query })) {
          mutationRef.current += 1;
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
    if (rows === publication.current.rows) return;
    if (!canPublish() && publication.queryInFlight) publication.deferRefresh();
    mutationRef.current += 1;
    publication.update({ rows });
  }, [canPublish, publication]);

  useEffect(() => {
    if (!ready || !isTauriRuntime()) return;
    // The show-time filter reset and visibility revision are batched. A new
    // query replaces the deferred refresh, so we don't reload the old filter.
    if (requestedQuery.current !== query) {
      requestedQuery.current = query;
      void fetchFirstPage();
    } else if (canPublish()) {
      const sameQuery = publication.current.settledQuery === query;
      if (sameQuery && !publication.refreshPending) publication.flush();
      else if (!publication.queryInFlight) void fetchFirstPage(sameQuery);
    }
  }, [canPublish, fetchFirstPage, publication, query, ready, visibilityRevision]);

  const loadMore = useCallback(async () => {
    const { loading, hasMore, settledQuery } = publication.current;
    if (!canPublish() || term || loading || !hasMore || settledQuery !== query || publication.refreshPending) return;
    publication.update({ loading: true });
    try {
      for (let attempt = 0; attempt < MAX_PAGE_ATTEMPTS; attempt++) {
        const revision = publication.queryRevision;
        const mutation = mutationRef.current;
        const rows = await invoke<ClipboardEntry[]>("get_clipboard_history", {
          limit: PAGE_SIZE + 1,
          offset: publication.current.rows.length,
          contentType: typeFilter ?? undefined,
        });
        if (revision !== publication.queryRevision || query !== queryRef.current) return;
        // A copy or deletion landed while the page loaded: the backend may
        // have counted it or not, so the offset is asked for again.
        if (mutation !== mutationRef.current) continue;
        const more = rows.length > PAGE_SIZE;
        mutationRef.current += 1;
        publication.update({
          rows: appendPage(publication.current.rows, more ? rows.slice(0, PAGE_SIZE) : rows),
          hasMore: more,
        });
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
      const byId = new Map(entries.map((entry) => [entry.id, entry]));
      updateRows(publication.current.rows.filter((entry) => {
        const removed = byId.get(entry.id);
        return !removed || !isEntry(entry, removed);
      }));
    },
    [publication, updateRows]
  );

  const fetchRef = useRef(refetch);
  fetchRef.current = refetch;
  const termRef = useRef(term);
  termRef.current = term;
  const filterRef = useRef(typeFilter);
  filterRef.current = typeFilter;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const subscriptions = [
      listen<ClipboardEntry>("clipboard-updated", ({ payload }) => {
        if (termRef.current) {
          void fetchRef.current(true);
          return;
        }
        const { rows, hasMore } = publication.current;
        updateRows(insertEntry(rows, payload, filterRef.current, hasMore));
      }),
      listen<number>("clipboard-removed", ({ payload }) => {
        updateRows(removeEntries(publication.current.rows, [payload]));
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
  };
};
