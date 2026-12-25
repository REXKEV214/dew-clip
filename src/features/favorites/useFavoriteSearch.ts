import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ClipboardEntry, FavoriteItem } from "../../shared/types";
import type { TypeFilter } from "../../shared/lib/clipboardTypes";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import type { useSidePanel } from "../app/useSidePanel";
import type { PreviewEntry } from "../preview/useSpacePreview";
import { favoritePreview, inTab, matchFavorites, type FavoriteTab } from "./favoriteList";

const WAIT_FOR_FAVORITES_MS = 150;
const listFavorites = () => invoke<FavoriteItem[]>("list_favorites");

// 常用面板排序时直接更新同一个数组。没有搜索且面板关闭时，只标记数据过期。
export function useFavoriteLibrary(searching: boolean, panelOpen = false, read = isTauriRuntime() ? listFavorites : null) {
  const [items, setItems] = useState<FavoriteItem[]>([]);
  const [ready, setReady] = useState(!read);
  const revision = useRef(0);
  const needsRead = useRef(Boolean(read));
  const active = useRef({ searching, panelOpen });
  useLayoutEffect(() => { active.current = { searching, panelOpen }; }, [searching, panelOpen]);

  const refresh = useCallback(async () => {
    if (!read) return;
    const request = ++revision.current;
    needsRead.current = false;
    try {
      const latest = await read();
      if (request !== revision.current) return;
      setItems(latest);
      setReady(true);
    } catch (error) {
      if (request !== revision.current) return;
      console.error("list_favorites", error);
      // 沿用上次成功读取的内容，本次搜索可以继续选中历史。
      needsRead.current = true;
      setReady(active.current.searching);
    }
  }, [read]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const subscription = listen("favorites-changed", () => {
      if (active.current.searching || active.current.panelOpen) {
        void refresh();
      } else {
        revision.current++;
        needsRead.current = true;
        setReady(false);
      }
    });
    return () => void subscription.then(off => off());
  }, [refresh]);

  // 搜索和面板可以同时打开，分别在开始搜索、打开面板时重试。继续输入不重试。
  useEffect(() => {
    if (!needsRead.current) return;
    if (searching) void refresh();
    else setReady(false);
  }, [searching, refresh]);
  useEffect(() => {
    if (panelOpen && needsRead.current) void refresh();
  }, [panelOpen, refresh]);

  return { items, setItems, refresh, ready };
}

export interface FavoritePanelRequest {
  query: string;
  tab: FavoriteTab;
  edit?: FavoriteItem;
}

interface SearchOptions {
  history: ClipboardEntry[];
  search: string;
  typeFilter: TypeFilter | null;
  batchMode: boolean;
  filtersActive: boolean;
}

const searchEnabled = ({ search, batchMode, filtersActive }: SearchOptions) =>
  Boolean(search.trim()) && !batchMode && !filtersActive;

export function useFavoriteResults(
  options: SearchOptions, favorites: FavoriteItem[], loaded: boolean,
) {
  const { history, search, typeFilter } = options;
  const enabled = searchEnabled(options);
  const waiting = enabled && !loaded;
  const [expired, setExpired] = useState(false);
  useEffect(() => {
    if (!waiting) {
      setExpired(false);
      return;
    }
    const timer = window.setTimeout(() => setExpired(true), WAIT_FOR_FAVORITES_MS);
    return () => window.clearTimeout(timer);
  }, [waiting]);

  const matches = useMemo(() => enabled ? matchFavorites(favorites, search, typeFilter) : null,
    [enabled, favorites, search, typeFilter]);
  // 页码、批量选择和加载更多仍只使用 history。
  const rows = useMemo<PreviewEntry[]>(() => matches?.top.length
    ? [...matches.top.map(item => favoritePreview(item)), ...history]
    : history, [matches, history]);
  return { rows, matches, ready: !waiting || expired };
}

export function useFavoriteSearch(options: SearchOptions, panels: ReturnType<typeof useSidePanel>) {
  const { search } = options;
  const { open, panel, favoritesMounted } = panels;
  const library = useFavoriteLibrary(searchEnabled(options), favoritesMounted);
  const results = useFavoriteResults(options, library.items, library.ready);
  const [request, setRequest] = useState<FavoritePanelRequest | null>(null);
  const viewAll = useCallback(() => {
    if (!results.matches) return;
    setRequest({ query: search, tab: results.matches.tab });
    open("favorites");
  }, [open, results.matches, search]);
  const edit = useCallback((item: FavoriteItem) => {
    setRequest({ query: "", tab: inTab(item, "text") ? "text" : "media", edit: item });
    open("favorites");
  }, [open]);
  useEffect(() => {
    if (request && panel.kind === "favorites") setRequest(null);
  }, [request, panel.kind]);
  return { ...results, library, request, viewAll, edit };
}
