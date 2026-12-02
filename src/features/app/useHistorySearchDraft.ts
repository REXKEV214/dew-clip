import { useCallback, useRef } from "react";
import { useLiveSearchController } from "../../shared/hooks/useLiveSearch";
import type { SearchBoxHandle } from "./SearchBox";

const SEARCH_DELAY_MS = 150;

export const useHistorySearchDraft = () => {
  const liveSearch = useLiveSearchController(SEARCH_DELAY_MS);
  const { getDraft, search } = liveSearch;
  const searchRef = useRef<SearchBoxHandle | null>(null);

  const hasSearchText = useCallback(() => Boolean(getDraft() || search), [getDraft, search]);
  const isSearchPending = (settled: boolean) => getDraft().trim() !== search || !settled;
  const flushSearch = () => liveSearch.flush(getDraft());

  return { liveSearch, searchRef, hasSearchText, isSearchPending, flushSearch };
};
