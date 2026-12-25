import { forwardRef, memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Virtuoso, type Components, type ListProps, type VirtuosoHandle } from "react-virtuoso";
import { Clipboard, SearchX } from "lucide-react";
import { selectionIndex, selectionKey, type HistorySelection } from "../app/useHistorySelection";
import type { ReactNode } from "react";
import type { Translate } from "../../shared/types";
import type { PreviewEntry } from "../preview/useSpacePreview";
import { historyViewport, nudgeHistoryPaint, resetHistoryScroll, watchHistoryViewport } from "./historyViewport";

/**
 * Rows get ready this far outside the view, in px, so pictures are in before
 * they show. More below: that is the way the list is usually scrolled.
 */
const LIST_RENDER_AHEAD = { top: 300, bottom: 600 };

type ShowCardMenu = (item: PreviewEntry, at: { x: number; y: number }) => void;

export interface ClipboardListHandle {
  resetForShow: (show: AbortSignal) => boolean;
  showSelectedMenu: (show: ShowCardMenu) => void;
}

export interface CardSelection {
  selectedItem?: PreviewEntry;
  batchMode: boolean;
  batchIds: ReadonlySet<number>;
}

interface ClipboardListProps {
  t: Translate;
  items: PreviewEntry[];
  loaded: boolean;
  searching: boolean;
  onShowAll: () => void;
  onClearFilters?: () => void;
  hasMore: boolean;
  loading: boolean;
  show: AbortSignal | null;
  queryReady: boolean;
  historySelection: HistorySelection;
  selection: CardSelection;
  onLoadMore: () => void;
  renderItem: (item: PreviewEntry, index: number, selection: CardSelection) => ReactNode;
}

interface ListContext {
  t: Translate;
  loading: boolean;
  selection: CardSelection;
}

// Defined once: components created during render are remounted on every render.
const LIST_COMPONENTS: Components<PreviewEntry, ListContext> = {
  List: forwardRef<HTMLDivElement, ListProps & { context?: ListContext }>(({ context: _context, ...props }, ref) =>
    <div {...props} ref={ref} data-history-list="" />),
  Header: () => <div className="list-start" />,
  Footer: ({ context }) =>
    context?.loading ? <div className="list-footer">{context.t("loading")}</div> : <div className="list-end" />,
};

// By entry, not index: a new copy shifts every index.
const itemKey = (_index: number, item: PreviewEntry) => {
  const { source, id, createdAt } = selectionKey(item);
  return `${source}:${id}:${createdAt}`;
};

const ClipboardList = forwardRef<ClipboardListHandle, ClipboardListProps>(
  ({ t, items, loaded, searching, onShowAll, onClearFilters, hasMore, loading, show, queryReady, historySelection, selection, onLoadMore, renderItem }, ref) => {
    const selected = useSyncExternalStore(historySelection.subscribe, historySelection.get);
    const selectedIndex = useMemo(() => selectionIndex(items, selected), [items, selected]);
    const selectedItem = selection.batchMode || selectedIndex === null ? undefined : items[selectedIndex];
    const virtuosoRef = useRef<VirtuosoHandle>(null);
    const scrollerRef = useRef<HTMLElement | null>(null);
    const scrolledFor = useRef<AbortSignal | null>(null);
    const [scroller, setScrollerElement] = useState<HTMLElement | null>(null);
    const [listKey, setListKey] = useState(0);

    const resetForShow = useCallback((signal: AbortSignal) => {
      const scroller = scrollerRef.current;
      if (signal.aborted || !scroller) return false;
      nudgeHistoryPaint(scroller, signal);
      if (scrolledFor.current === signal || !historyViewport(scroller)) return false;
      const reset = resetHistoryScroll(scroller, () => virtuosoRef.current?.scrollTo({ top: 0, behavior: "auto" }));
      if (reset) scrolledFor.current = signal;
      return reset;
    }, []);
    const showSelectedMenu = useCallback((showMenu: ShowCardMenu) => {
      const target = historySelection.get();
      const index = selectionIndex(items, target);
      if (index === null) return;
      const item = items[index];
      virtuosoRef.current?.scrollIntoView({
        index, behavior: "auto",
        done: () => {
          if (historySelection.get() !== target) return;
          const card = document.getElementById(item.favorite ? `search-favorite-${item.id}` : `clipboard-item-${item.id}`);
          if (!card?.classList.contains("is-selected")) return;
          const bounds = card.getBoundingClientRect();
          showMenu(item, { x: bounds.right, y: bounds.top });
        },
      });
    }, [historySelection, items]);
    useImperativeHandle(ref, () => ({ resetForShow, showSelectedMenu }), [resetForShow, showSelectedMenu]);

    const hasItems = items.length > 0;
    useLayoutEffect(() => {
      if (!queryReady || !hasItems || !scroller || !show) return;
      return watchHistoryViewport(scroller, show, () => resetForShow(show), () => {
        if (import.meta.env.DEV) {
          console.info("[history] Remounting the blank clipboard list");
          if ("__DEWCLIP_HISTORY_DIAGNOSTICS__" in window) {
            window.dispatchEvent(new Event("history-list-remount"));
          }
        }
        setListKey((key) => key + 1);
      });
    }, [hasItems, queryReady, resetForShow, scroller, show]);

    useEffect(() => {
      if (selectedIndex !== null) {
        virtuosoRef.current?.scrollIntoView({ index: selectedIndex, behavior: "auto" });
      }
    }, [selectedIndex]);

    const setScroller = useCallback((element: HTMLElement | Window | null) => {
      scrollerRef.current = element instanceof HTMLElement ? element : null;
      setScrollerElement(scrollerRef.current);
    }, []);
    // Set directly: a render per scroll start would cost more than it saves.
    const markScrolling = useCallback(
      (scrolling: boolean) => scrollerRef.current?.classList.toggle("is-scrolling", scrolling),
      []
    );
    const itemContent = useCallback(
      (index: number, item: PreviewEntry, context: ListContext) => (
        <div className="list-row">{renderItem(item, index, context.selection)}</div>
      ),
      [renderItem]
    );
    const endReached = useCallback(() => {
      if (hasMore && !loading) onLoadMore();
    }, [hasMore, loading, onLoadMore]);
    const rangeChanged = useCallback(({ endIndex }: { endIndex: number }) => {
      if (endIndex >= items.length - 40) endReached();
    }, [endReached, items.length]);
    const context = useMemo(() => ({ t, loading, selection: { ...selection, selectedItem } }), [loading, selectedItem, selection, t]);

    if (loaded && items.length === 0 && queryReady) {
      return (
        <div className="empty-state" role="status">
          {searching || onClearFilters ? <SearchX size={32} strokeWidth={1.45} /> : <Clipboard size={32} strokeWidth={1.45} />}
          <p className="empty-title">{t(onClearFilters ? "empty_filter" : searching ? "empty_search" : "empty_title")}</p>
          {searching || onClearFilters
            ? <button className="empty-reset" type="button" onClick={onClearFilters ?? onShowAll}>
                {t(onClearFilters ? "clear_filters" : "show_all_history")}
              </button>
            : <p className="empty-hint">{t("empty_hint")}</p>}
        </div>
      );
    }

    return (
      <Virtuoso
        key={listKey}
        ref={virtuosoRef}
        scrollerRef={setScroller}
        isScrolling={markScrolling}
        className="clipboard-list"
        defaultItemHeight={80}
        data={items}
        context={context}
        computeItemKey={itemKey}
        itemContent={itemContent}
        endReached={endReached}
        rangeChanged={rangeChanged}
        increaseViewportBy={LIST_RENDER_AHEAD}
        components={LIST_COMPONENTS}
      />
    );
  }
);

ClipboardList.displayName = "ClipboardList";

export default memo(ClipboardList);
