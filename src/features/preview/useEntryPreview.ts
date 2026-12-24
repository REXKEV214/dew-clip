import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { selectionIndex, selectionKey, type useHistorySelection } from "../app/useHistorySelection";
import type { useSidePanel } from "../app/useSidePanel";
import type { FavoritesPanelHandle } from "../favorites/FavoritesPanel";
import type { PreviewPanelHandle } from "./PreviewPanel";
import { canPreview, entryIdFromCard, panelAfterPreview, useSpacePreview, type PreviewEntry } from "./useSpacePreview";

interface PreviewOptions {
  items: PreviewEntry[];
  search: string;
  model: ReturnType<typeof useHistorySelection>;
  panels: ReturnType<typeof useSidePanel>;
  favoritesRef: RefObject<FavoritesPanelHandle | null>;
  enabled: boolean;
  sequentialActive: boolean;
}

export function useEntryPreview({ items, search, model, panels, favoritesRef, enabled, sequentialActive }: PreviewOptions) {
  const { requestedKind, open, closePreview, underPreview } = panels;
  const { selection, query, ready, getSelectedIndex, setSelectedIndex, markReplacement } = model;
  const panelRef = useRef<PreviewPanelHandle>(null);
  const shownQuery = useRef<string | null>(query);
  const [preview, setPreview] = useState<PreviewEntry | null>(null);
  const fromFavorites = preview?.favoriteQuery !== undefined;
  const index = preview && !fromFavorites ? selectionIndex(items, selectionKey(preview)) : null;
  const entry = fromFavorites ? preview : index === null ? null : items[index];

  const show = (item: PreviewEntry) => {
    if (!canPreview(item)) return;
    if (item.favoriteQuery !== undefined) {
      if (!favoritesRef.current?.selectPreview(item)) return;
    } else {
      // 按下空格到松开之间，列表可能已换过位置或复用了编号。
      const current = selectionIndex(items, selectionKey(item));
      if (current === null) return;
      setSelectedIndex(current);
    }
    shownQuery.current = query;
    setPreview(item);
    open("preview");
  };

  const hide = useCallback(() => {
    setPreview(null);
    closePreview(panelAfterPreview(underPreview.current, sequentialActive));
  }, [closePreview, sequentialActive, underPreview]);
  const { press, cancel } = useSpacePreview({ enabled, onOpen: show, onClose: hide });
  const close = useCallback(() => {
    cancel();
    hide();
  }, [cancel, hide]);
  const reset = useCallback(() => {
    cancel();
    setPreview(null);
  }, [cancel]);

  const missing = useCallback(() => {
    markReplacement();
    close();
  }, [close, markReplacement]);

  const select = (next: number | null) => {
    setSelectedIndex(next);
    if (next === null || requestedKind.current !== "preview") return;
    if (canPreview(items[next])) setPreview(items[next]);
    else close();
  };

  // 新搜索要等列表选定结果，再一起切换预览。普通刷新仍只跟随原记录。
  useLayoutEffect(() => {
    if (!preview) return;
    if (requestedKind.current !== "preview") {
      reset();
      return;
    }
    if (fromFavorites) return;
    const selected = getSelectedIndex();
    if (shownQuery.current !== query) {
      if (!ready) {
        // 等待期间退格回到原搜索词，也要重新跟随列表的选择。
        shownQuery.current = null;
        return;
      }
      shownQuery.current = query;
      if (selected === null) close();
      else select(selected);
    } else if (!entry || selected !== index || !selection.get()?.explicit) close();
  });

  const toggle = (space: boolean) => {
    if (requestedKind.current === "preview") {
      close();
      return;
    }
    const card = space ? model.hoveredCard() : null;
    const hovered = entryIdFromCard(card?.id);
    let item: PreviewEntry | null | undefined;
    if (card?.dataset.searchFavoriteId) {
      item = items.find(row => row.favorite && row.id === Number(card.dataset.searchFavoriteId));
    } else if (hovered !== null) {
      item = items.find(row => !row.favorite && row.id === hovered);
    } else {
      item = favoritesRef.current?.previewAtFocus(card?.dataset.favoriteId);
      if (item === undefined) {
        const selected = getSelectedIndex();
        if (selected !== null) item = items[selected];
      }
    }
    if (!item) return;
    if (space) press(item);
    else {
      cancel();
      show(item);
    }
  };

  return {
    entry, query: preview?.favoriteQuery ?? search, panelRef, fromFavorites, select, toggle, close, reset, missing,
    setFavorite: setPreview,
    consumeReplacement: model.consumeReplacement,
    handleFavoriteKey: (event: KeyboardEvent) => {
      if (entry && fromFavorites) favoritesRef.current?.handlePreviewKey(event, entry);
    },
  };
}
