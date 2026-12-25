import { useEffect, useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { SidePanelKind } from "../../shared/types";
import { cycleTypeFilter, isEditableEntry, type TypeFilter } from "../../shared/lib/clipboardTypes";
import type { useEntryPreview } from "../preview/useEntryPreview";
import type { PreviewEntry } from "../preview/useSpacePreview";
import type { SearchSelection } from "./SearchBox";
import type { HistoryFiltersState } from "./useHistoryFilters";
import { isBrowserFindSuppressed, isRecordingHotkey } from "../../shared/lib/blockBrowserAccelerators";
import { resolveKey } from "./keyboardRules";

interface KeyboardOptions {
  items: PreviewEntry[];
  /** The list's own keys apply (not while settings or an editing panel is open). */
  enabled: boolean;
  selectedIndex: number | null;
  explicitSelection?: boolean;
  setSelectedIndex: (index: number | null) => void;
  typeFilter: TypeFilter | null;
  setTypeFilter: (filter: TypeFilter | null) => void;
  paste: (entry: PreviewEntry) => void;
  pastePlain: (entry: PreviewEntry) => void;
  copy: (entry: PreviewEntry) => void;
  remove: (entry: PreviewEntry) => void;
  edit?: (entry: PreviewEntry) => void;
  menu?: (entry: PreviewEntry) => void;
  openFavorites?: () => void;
  undoDelete?: () => void;
  filters?: Pick<HistoryFiltersState, "open" | "setOpen">;
  preview?: ReturnType<typeof useEntryPreview>;
  focusSearch: (selection: SearchSelection) => void;
  openSettings?: () => void;
  searchPending: () => boolean;
  flushSearch: () => void;
  isSearchComposing: (inSearch: boolean) => boolean;
  isComposing: () => boolean;
  requestCloseWindow: () => void;
  settingFixedPosition?: boolean;
  /** Esc: closes what's open. False when nothing was. */
  dismiss: (inSearch: boolean) => boolean;
  panel: SidePanelKind | null;
  /** Settings or setting the fixed position. */
  blocked: boolean;
  batchCount: number;
  canSelectAll: boolean;
  /** Cmd+A on the list: batch mode with everything shown ticked. */
  startBatchSelectAll: () => void;
  toggleSelectAll: () => void;
  requestBatchDelete: () => void;
}

export const isField = (target: EventTarget | null) =>
  target instanceof HTMLElement &&
  (target.matches("input, textarea, select") || target.isContentEditable);

export const hasOpenDialog = () => document.querySelector("[aria-modal='true']") !== null;

export const isInteractiveControl = (target: EventTarget | null) =>
  target instanceof Element && Boolean(target.closest(
    "button, a[href], summary, video[controls], audio[controls], [role='button'], [role='tab'], " +
    "[role='link'], [role='checkbox'], [role='switch'], [role='radio'], [role='option'], [role='menuitem'], [role='slider']"
  ));

const hasActiveTextSelection = (target: EventTarget | null) =>
  target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement
    ? target.selectionStart !== target.selectionEnd
    : Boolean(window.getSelection()?.toString());

export const useKeyboard = (options: KeyboardOptions) => {
  const ref = useRef(options);
  // 侧栏可能还在延迟加载。按键只能使用已经显示出来的列表和回调。
  useLayoutEffect(() => { ref.current = options; });

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const current = ref.current;
      if (event.defaultPrevented && !isBrowserFindSuppressed(event)) return;
      if ((event.key === "ArrowUp" || event.key === "ArrowDown") && event.target instanceof Element &&
          event.target.closest("[data-queue-reorder]")) return;
      if ((event.key === "Enter" || event.key === " ") && isInteractiveControl(event.target)) return;
      const inSearch = event.target instanceof HTMLElement && event.target.classList.contains("searchbox-input");
      if (event.isComposing || event.key === "Process" || event.keyCode === 229 ||
          current.isSearchComposing(inSearch) || current.isComposing()) return;
      if (event.key === "Tab" && !inSearch && event.target instanceof Element &&
          event.target !== document.body && event.target !== document.documentElement &&
          !event.target.closest(".list-area")) return;
      if (event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey && event.key === "," &&
          current.openSettings && !hasOpenDialog() && !isRecordingHotkey()) {
        event.preventDefault();
        current.openSettings();
        return;
      }
      const inFavorite = event.target instanceof Element && Boolean(event.target.closest(".favorites-panel"));
      const dialogOpen = hasOpenDialog();
      const preview = current.preview;
      if (preview?.entry && !dialogOpen && !current.blocked && !isRecordingHotkey() &&
          preview.panelRef.current?.handleKey(event)) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      if (!dialogOpen && preview?.fromFavorites) {
        preview.handleFavoriteKey(event);
        if (event.defaultPrevented) return;
      }
      const selectedIndex = current.selectedIndex;
      const action = resolveKey(event, {
        dialogOpen,
        filtersOpen: current.filters?.open && document.querySelectorAll("[aria-modal='true']").length === 1,
        recordingHotkey: isRecordingHotkey(),
        settingFixedPosition: current.settingFixedPosition,
        inSearch,
        emptySearch: inSearch && event.target instanceof HTMLInputElement && !event.target.value,
        inField: isField(event.target),
        panel: current.panel,
        blocked: current.blocked,
        listKeys: current.enabled && !inFavorite && !preview?.fromFavorites,
        inFavorites: current.enabled && inFavorite,
        itemCount: current.items.length,
        selectedIndex,
        explicitSelection: current.explicitSelection === true,
        batchCount: current.batchCount,
        canSelectAll: current.canSelectAll,
        searchPending: current.searchPending(),
        hasTextSelection: event.metaKey && event.key.toLowerCase() === "c" && hasActiveTextSelection(event.target),
      });
      if (action.type === "ignore") return;
      if (action.type === "typeInSearch") {
        current.focusSearch("end");
        return;
      }
      event.preventDefault();
      const selected = selectedIndex === null ? undefined : current.items[selectedIndex];
      const targetsCard = ["paste", "pastePlain", "pasteIndex", "copy", "edit", "menu", "remove",
        "select", "spacePreview", "togglePreview"].includes(action.type);
      if ((targetsCard || action.type === "consume") && preview?.consumeReplacement()) {
        event.stopPropagation();
        return;
      }
      if (targetsCard && preview?.entry && !preview.fromFavorites && preview.entry !== selected) {
        preview.close();
        event.stopPropagation();
        return;
      }

      switch (action.type) {
        case "closeWindow":
          current.requestCloseWindow();
          return;
        case "escape":
          if (!current.dismiss(inSearch)) {
            if (isField(event.target)) (event.target as HTMLElement).blur();
            invoke("escape_window_cmd").catch(console.error);
          }
          return;
        case "focusSearch":
          current.focusSearch("all");
          return;
        case "toggleFilters":
          current.filters?.setOpen(open => !open);
          return;
        case "spacePreview":
        case "togglePreview":
          preview?.toggle(action.type === "spacePreview");
          return;
        case "edit":
          if (selected && (selected.favorite || isEditableEntry(selected.content_type))) current.edit?.(selected);
          return;
        case "menu":
          if (selected) current.menu?.(selected);
          return;
        case "openFavorites":
          current.openFavorites?.();
          return;
        case "undoDelete":
          current.undoDelete?.();
          return;
        case "flushSearch":
          event.stopPropagation();
          current.flushSearch();
          return;
        case "cycleType":
          current.setTypeFilter(cycleTypeFilter(current.typeFilter, action.step));
          return;
        case "select":
          current.setSelectedIndex(action.index);
          return;
        case "paste":
          event.stopPropagation();
          if (selected) current.paste(selected);
          return;
        case "pastePlain":
          event.stopPropagation();
          if (selected) current.pastePlain(selected);
          return;
        case "pasteIndex":
          current.paste(current.items[action.index]);
          return;
        case "copy":
          if (selected) current.copy(selected);
          return;
        case "remove":
          if (selected && !selected.favorite) current.remove(selected);
          return;
        case "startBatchSelectAll":
          current.startBatchSelectAll();
          return;
        case "toggleSelectAll":
          current.toggleSelectAll();
          return;
        case "batchDelete":
          current.requestBatchDelete();
          return;
        case "consume":
          return;
      }
    };

    // Before the search box sees Return: with an item picked, it pastes that item.
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);
};
