import { lazy, startTransition, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import AppHeader from "./features/app/AppHeader";
import { HistorySearchBox } from "./features/app/SearchBox";
import HistoryFilters from "./features/app/HistoryFilters";
import { useHistoryFilters } from "./features/app/useHistoryFilters";
import { useCardContextMenu } from "./features/app/useCardContextMenu";
import { useFavoriteDialog } from "./features/app/useFavoriteDialog";
import { useHistorySearchDraft } from "./features/app/useHistorySearchDraft";
import { useWindowPin } from "./features/app/useWindowPin";
import { useWindowPresentation } from "./features/app/useWindowPresentation";
import TypeTabs from "./features/app/TypeTabs";
import FixedPositionBanner from "./features/app/FixedPositionBanner";
import RecordingPauseBanner, { useRecordingPause } from "./features/app/RecordingPauseBanner";
import ClipboardAccessBanner from "./features/app/ClipboardAccessBanner";
import { useSettings } from "./features/app/useSettings";
import { useOverlays } from "./features/app/useOverlays";
import { useHistory } from "./features/app/useHistory";
import { clearSearchAfterLongHide, createPanelShows, createSearchReset, useSearchAfterPanelClose, useSearchOnShow } from "./features/app/panelShows";
import HistoryUndo, { useHistoryUndo, type PendingHistoryDeletion } from "./features/app/HistoryUndo";
import { useHistorySelection } from "./features/app/useHistorySelection";
import { useSidePanel } from "./features/app/useSidePanel";
import { usePasteActions } from "./features/app/usePasteActions";
import { hasOpenDialog, useKeyboard } from "./features/app/useKeyboard";
import { useWindowClose, type UnsavedChangesHandle } from "./features/app/useWindowClose";
import { useUpdateStatus } from "./features/app/useUpdateStatus";
import { UpdateBanner, UpdateDialog } from "./features/app/UpdateNotice";
import { useShortcutBadges } from "./features/app/useShortcutBadges";
import ClipboardCard from "./features/clipboard/ClipboardCard";
import ClipboardList, { type CardSelection, type ClipboardListHandle } from "./features/clipboard/ClipboardList";
import type { FavoritesPanelHandle } from "./features/favorites/FavoritesPanel";
import { FavoriteSearchResult } from "./features/favorites/FavoriteSearchResult";
import { useFavoriteActions } from "./features/favorites/useFavoriteActions";
import { useFavoriteSearch } from "./features/favorites/useFavoriteSearch";
import AddFavoriteDialog from "./features/favorites/AddFavoriteDialog";
import type { TranslationConfig } from "./features/translate/config";
import type { EditPanelHandle } from "./features/edit/EditPanel";
import { useSequentialQueue } from "./features/queue/useSequentialQueue";
import {
  allVisibleSelected,
  applyEntryStates,
  batchDeleteMessage,
  deletionRequest,
  entryKey,
  refreshSelection,
  selectAllVisible,
  selectionCounts,
  toggleSelectAllVisible,
  type EntryKey,
  type EntryState,
} from "./features/batch/batchSelection";
import { useEntryPreview } from "./features/preview/useEntryPreview";
import { usePreviewActions } from "./features/preview/usePreviewActions";
import type { PreviewEntry } from "./features/preview/useSpacePreview";
import { useIgnoredApps } from "./features/settings/useIgnoredApps";
import PermissionOnboarding from "./shared/components/PermissionOnboarding";
import { ConfirmDialog, ToastContainer } from "./shared/components/Overlays";
import { useContextMenuBlock } from "./shared/hooks/useContextMenuBlock";
import { useFocusCoordinator } from "./shared/hooks/useFocusCoordinator";
import type { TypeFilter } from "./shared/lib/clipboardTypes";
import { isTauriRuntime } from "./shared/lib/tauriRuntime";
import { getHotkeyDisplayTokens } from "./shared/lib/hotkeyDisplay";
import { formatError } from "./shared/lib/errorMessage";
import { trayTranslations } from "./locales";
import { useItemRemoval } from "./features/app/useItemRemoval";
import { mirrorAppearance } from "./shared/lib/appearance";
import type { ClipboardEntry } from "./shared/types";
import type { ModalHandoff } from "./shared/lib/nativeMenu";

const FavoritesPanel = lazy(() => import("./features/favorites/FavoritesPanel"));
const EditPanel = lazy(() => import("./features/edit/EditPanel"));
const TranslatePanel = lazy(() => import("./features/translate/TranslatePanel"));
const BatchPanel = lazy(() => import("./features/batch/BatchPanel"));
const QueuePanel = lazy(() => import("./features/queue/QueuePanel"));
const PreviewPanel = lazy(() => import("./features/preview/PreviewPanel"));
const SettingsPage = lazy(() => import("./features/settings/components/SettingsPage"));

const App = () => {
  useFocusCoordinator();
  useContextMenuBlock();

  const settings = useSettings();
  const { t, flag, values, ready, save } = settings;
  const { toasts, pushToast, confirmDialog, openConfirm, closeConfirm } = useOverlays(t);
  const ignoredApps = useIgnoredApps(settings, pushToast);
  const recordingPause = useRecordingPause();
  const queue = useSequentialQueue();
  const sequentialActive = queue.kind !== "inactive";
  const sequentialActiveRef = useRef(sequentialActive);
  sequentialActiveRef.current = sequentialActive;
  const sequentialHotkey = getHotkeyDisplayTokens(values["app.sequential_hotkey"] ?? "Alt+V", { preferMacSymbols: true })
    .map(({ label }) => label).join("");

  const [showSettings, setShowSettings] = useState(false);
  const showSettingsRef = useRef(showSettings);
  showSettingsRef.current = showSettings;
  const { liveSearch, searchRef, hasSearchText, isSearchPending, flushSearch } = useHistorySearchDraft();
  const { search, clear: clearSearch } = liveSearch;
  const filters = useHistoryFilters();
  const { isFiltering, clearFilters } = filters;
  const [typeFilter, setTypeFilter] = useState<TypeFilter | null>(null);
  const { isWindowPinned, windowPinnedRef, pinMode, togglePinned, selectPinMode } = useWindowPin(settings, pushToast);
  const [settingFixedPosition, setSettingFixedPosition] = useState(false);
  const updateError = () => pushToast(t("update_failed"), 3000);
  const canOpenUpdate = useCallback(() => !settingFixedPosition && !hasOpenDialog(), [settingFixedPosition]);
  const updates = useUpdateStatus(canOpenUpdate, updateError);
  const { dialogRelease, snapshot: updateStatus } = updates;
  const [editing, setEditing] = useState<ClipboardEntry | null>(null);
  const [batchItems, setBatchItems] = useState<ClipboardEntry[]>([]);
  const [batchDeleting, setBatchDeleting] = useState(false);
  const [translationConfig, setTranslationConfig] = useState<TranslationConfig | null>(null);
  const canTranslate = translationConfig?.available ?? false;

  const listRef = useRef<ClipboardListHandle | null>(null);
  const publishHistoryRef = useRef(true);
  const [visibilityRevision, reviseVisibility] = useState(0);
  const [longHidden, setLongHidden] = useState(false);
  const hiddenAt = useRef<number | null>(null);
  const [historyShow, setHistoryShow] = useState<AbortSignal | null>(null);
  const canPublishHistory = useCallback(
    () => publishHistoryRef.current && document.visibilityState === "visible",
    [],
  );

  const { query, items, hasMore, loading, loaded, loadFailed, settled, readyForViewport, loadMore, refetch, removeItems, deleteOne } = useHistory(
    search,
    typeFilter,
    canPublishHistory,
    visibilityRevision,
    longHidden,
    filters.filter,
  );
  const panels = useSidePanel();
  const { panel, requestedKind, open: openPanel, close: closePanel, collapsed } = panels;
  const batchMode = panel.kind === "batch";
  const favorites = useFavoriteSearch({ history: items, search, typeFilter, batchMode, filtersActive: isFiltering }, panels);
  const listReady = readyForViewport && favorites.ready;
  const searchPending = isSearchPending(listReady);
  const openQueuePanel = useCallback(() => {
    setShowSettings(false);
    setEditing(null);
    setBatchItems([]);
    void openPanel("queue");
  }, [openPanel]);
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const batchItemsRef = useRef(batchItems);
  batchItemsRef.current = batchItems;

  const model = useHistorySelection(favorites.rows, query, listReady, batchMode);
  const { selection, getSelectedIndex, resetSelection, markKeyboardRemoval } = model;

  const deleteAfterPaste = flag("app.delete_after_paste");
  const moveToTopAfterPaste = flag("app.move_to_top_after_paste", true);

  const clearSearchAndFilters = useCallback(() => {
    clearSearch();
    clearFilters();
  }, [clearSearch, clearFilters]);
  const [searchReset] = useState(() => createSearchReset(() => windowPinnedRef.current, clearSearchAndFilters));

  const showAll = useCallback(() => {
    clearSearchAndFilters();
    setTypeFilter(null);
  }, [clearSearchAndFilters]);

  const { paste, pasteImageText, copyOnly, failed, showPasteNotice, showPendingPasteNotice } = usePasteActions({
    t,
    pushToast,
    openConfirm,
    closeConfirm,
    hiddenAt,
    deleteAfterPaste,
    moveToTopAfterPaste,
    afterPaste: searchReset.pasted,
  });
  const pasteCallbacks = { afterPaste: searchReset.pasted, onPasteFailed: failed };
  const sequentialFailed = useCallback((error: unknown) => {
    const message = String(error);
    const localized = [
      "sequential_inactive", "sequential_queue_changed", "sequential_release_modifiers",
      "sequential_lines_too_few", "sequential_lines_too_many",
    ]
      .find((key) => message.includes(key));
    if (localized) pushToast(t(localized), 3000);
    else failed(error);
  }, [failed, pushToast, t]);

  const toggleBatch = useCallback((item: ClipboardEntry) => {
    setBatchItems((prev) =>
      prev.some((entry) => entry.id === item.id) ? prev.filter((entry) => entry.id !== item.id) : [...prev, item]
    );
  }, []);

  const { favoriteDialog, addFavorite, closeFavoriteDialog } = useFavoriteDialog();

  // Batch mode has no keyboard pick: a highlighted card would look ticked.
  const startBatch = useCallback(
    (item: ClipboardEntry) => {
      setEditing(null);
      setBatchItems([item]);
      void openPanel("batch");
    },
    [openPanel]
  );

  // Cmd+A on the list.
  const startBatchSelectAll = useCallback(() => {
    setEditing(null);
    setBatchItems(selectAllVisible([], itemsRef.current));
    void openPanel("batch");
  }, [openPanel]);

  const toggleSelectAll = useCallback(() => {
    setBatchItems((prev) => toggleSelectAllVisible(prev, itemsRef.current));
  }, []);

  // The ticked entries follow the list (pin state), so the confirmation counts right.
  useEffect(() => {
    setBatchItems((prev) => refreshSelection(prev, items));
  }, [items]);

  const historyUndo = useHistoryUndo(t, pushToast, settled && items.length === 0);
  const { recordDeletion } = historyUndo;

  const pasteImageTextEntry = useCallback(
    (item: ClipboardEntry) => void pasteImageText(item),
    [pasteImageText]
  );

  const editEntry = useCallback(
    (item: ClipboardEntry) => {
      setEditing(item);
      void openPanel("edit");
    },
    [openPanel]
  );

  // 翻译 shares 编辑's entry slot: only one panel is open at a time.
  const translateEntry = useCallback(
    (item: ClipboardEntry) => {
      setEditing(item);
      void openPanel("translate");
    },
    [openPanel]
  );

  const togglePin = useCallback(
    (item: ClipboardEntry) => {
      invoke("toggle_clipboard_pin", { ...entryKey(item), isPinned: !item.is_pinned }).catch((error) =>
        pushToast(t("pin_failed") + String(error), 3000)
      );
    },
    [pushToast, t]
  );

  const requestRemoval = useItemRemoval(t, openConfirm, closeConfirm);
  const { pasteItem, menuFor } = useFavoriteActions({ t, pushToast, ...pasteCallbacks, requestRemoval, editItem: favorites.edit });

  const deleteEntry = useCallback((item: ClipboardEntry, handoff?: ModalHandoff, keyboard = false) => {
    requestRemoval(item.is_pinned ? "pinned" : "history", () => {
      if (keyboard) markKeyboardRemoval(item);
      void deleteOne(item).then(recordDeletion).catch(error =>
        pushToast(String(error).includes("selection_changed") ? t("batch_selection_changed") : t("history_delete_failed"), 3000));
    }, handoff);
  }, [requestRemoval, deleteOne, markKeyboardRemoval, recordDeletion, pushToast, t]);

  const showCardMenu = useCardContextMenu({
    undoMenuItems: historyUndo.menuItems,
    t, pushToast, paste, startBatch, addFavorite, addIgnoredApp: ignoredApps.add, sequentialActive, sequentialFailed,
    edit: editEntry, translate: canTranslate ? translateEntry : undefined, togglePin, remove: deleteEntry, pasteImageText,
  });

  const closeSidePanel = useCallback(() => {
    setEditing(null);
    setBatchItems([]);
    void closePanel();
  }, [closePanel]);

  const previousQueueKind = useRef(queue.kind);
  useEffect(() => {
    if (previousQueueKind.current === queue.kind) return;
    previousQueueKind.current = queue.kind;
    if (!sequentialActive) {
      if (panel.kind === "queue") closeSidePanel();
      return;
    }
    if (isTauriRuntime()) {
      void getCurrentWindow().isVisible().then((visible) => {
        if (visible && sequentialActiveRef.current) openQueuePanel();
      }).catch(console.error);
    }
  }, [closeSidePanel, openQueuePanel, panel.kind, queue.kind, sequentialActive]);

  const stopSequential = () => void invoke("stop_sequential_session").catch(sequentialFailed);
  const startSequentialFromBatch = async (entries: EntryKey[]) => {
    await invoke("start_sequential_from_entries", { entries });
    if (windowPinnedRef.current) openQueuePanel();
  };

  const batchDeletingRef = useRef(false);
  const batchPastingRef = useRef(false);
  const deleteBatch = useCallback(
    async (frozen: EntryState[]) => {
      batchDeletingRef.current = true;
      setBatchDeleting(true);
      try {
        const deleted = await invoke<PendingHistoryDeletion | null>("delete_clipboard_entries", { items: frozen });
        removeItems(frozen);
        closeSidePanel();
        recordDeletion(deleted);
      } catch (error) {
        if (String(error).includes("selection_changed")) {
          // Something ticked was deleted, replaced or (un)pinned meanwhile:
          // bring the ticks up to date and let the user confirm again.
          const states = await invoke<EntryState[]>("get_clipboard_entry_states", {
            ids: frozen.map((item) => item.id),
          }).catch(() => null);
          if (states) setBatchItems((prev) => applyEntryStates(prev, states));
          pushToast(t("batch_selection_changed"), 3000);
        } else {
          pushToast(t("history_delete_failed"), 3000);
        }
        void refetch(true);
      } finally {
        batchDeletingRef.current = false;
        setBatchDeleting(false);
      }
    },
    [closeSidePanel, pushToast, recordDeletion, refetch, removeItems, t]
  );

  const requestBatchDelete = useCallback(() => {
    const selection = batchItemsRef.current;
    if (selection.length === 0 || batchDeletingRef.current) return;
    // Frozen now: what the dialog counts is exactly what gets deleted.
    const frozen = deletionRequest(selection);
    openConfirm({
      title: t("batch_delete_title"),
      message: batchDeleteMessage(t, selectionCounts(selection, itemsRef.current)),
      danger: true,
      confirmLabel: t("delete"),
      onConfirm: () => {
        closeConfirm();
        void deleteBatch(frozen);
      },
    });
  }, [closeConfirm, deleteBatch, openConfirm, t]);

  const toggleFavorites = useCallback(() => {
    if (panel.kind === "favorites") {
      closeSidePanel();
      return;
    }
    setEditing(null);
    setBatchItems([]);
    void openPanel("favorites");
  }, [closeSidePanel, openPanel, panel.kind]);

  const leaveSettings = useCallback(() => setShowSettings(false), []);
  const openSettings = useCallback(() => {
    if (hasOpenDialog() || settingFixedPosition) return;
    closeSidePanel();
    startTransition(() => setShowSettings(true));
  }, [closeSidePanel, settingFixedPosition]);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const listener = listen("open-settings", openSettings);
    return () => void listener.then(off => off());
  }, [openSettings]);

  // 常用's editor: Esc closes it before the panel, so unsaved text isn't lost.
  const [favoriteEditing, setFavoriteEditing] = useState(false);
  const favoritesRef = useRef<FavoritesPanelHandle>(null);
  const editRef = useRef<EditPanelHandle>(null);
  const translateRef = useRef<UnsavedChangesHandle>(null);
  const typingInPanel =
    panel.kind === "edit" || panel.kind === "translate" || (panel.kind === "favorites" && favoriteEditing);
  const searchBlocked = showSettings || settingFixedPosition || typingInPanel;
  const preview = useEntryPreview({
    items: favorites.rows, search, model, panels, favoritesRef, sequentialActive, enabled: !searchBlocked && !batchMode && !searchPending,
  });
  const { entry: previewEntry, reset: resetPreview, close: hidePreview } = preview;
  const { onSelection, deferCollapse, consumeRestore } = usePreviewActions({ preview, panels, t, pushToast, ...pasteCallbacks });
  useSearchAfterPanelClose(searchRef, panel.kind, searchBlocked);
  const focusOnShow = useSearchOnShow(searchRef, ready, searchBlocked, resetSelection, hidePreview);
  const windowClose = useWindowClose({
    t,
    blocked: () => settingFixedPosition || confirmDialog.show || batchDeletingRef.current ||
      batchPastingRef.current || favoritesRef.current?.isSaving() === true,
    hasUnsavedChanges: () => Boolean(
      favoritesRef.current?.hasUnsavedChanges() ||
      editRef.current?.hasUnsavedChanges() ||
      translateRef.current?.hasUnsavedChanges()
    ),
    hideWindow: async () => {
      resetPreview();
      await invoke("escape_window_cmd");
    },
    openConfirm,
    closeConfirm,
  });

  const dismiss = useCallback((inSearch: boolean) => {
    if (settingFixedPosition) return true;
    if (requestedKind.current === "preview") {
      hidePreview();
      return true;
    }
    if (panel.kind === "favorites" && (favoriteEditing || !inSearch) && favoritesRef.current?.dismiss()) return true;
    if (!showSettings && (hasSearchText() || isFiltering)) {
      clearSearchAndFilters();
      return true;
    }
    if (panel.kind === "favorites" && inSearch && favoritesRef.current?.dismiss()) return true;
    if (panel.kind) {
      closeSidePanel();
      return true;
    }
    if (showSettings) {
      leaveSettings();
      return true;
    }
    return false;
  }, [
    hidePreview, clearSearchAndFilters, closeSidePanel, hasSearchText, favoriteEditing, isFiltering, leaveSettings, panel.kind,
    requestedKind, settingFixedPosition, showSettings,
  ]);

  // 编辑, 翻译 and 常用's editor take typing: the list's keys stay off while they are open.
  const listKeys = !showSettings && !batchMode && !typingInPanel;
  const showShortcutBadges = useShortcutBadges(listKeys && !preview.fromFavorites && !settingFixedPosition && !confirmDialog.show && !favoriteDialog);

  useKeyboard({
    items: favorites.rows,
    enabled: listKeys,
    openSettings,
    filters,
    undoDelete: historyUndo.undoLatest,
    get selectedIndex() { return getSelectedIndex(); },
    get explicitSelection() { return selection.get()?.explicit; },
    setSelectedIndex: preview.select,
    preview,
    typeFilter,
    setTypeFilter,
    paste: entry => entry.favorite ? pasteItem(entry.favorite) : void paste(entry),
    pastePlain: entry => entry.favorite ? pasteItem(entry.favorite, true) : void paste(entry, "plain"),
    copy: entry => entry.favorite ? pasteItem(entry.favorite, false, true) : void copyOnly(entry),
    remove: entry => deleteEntry(entry, undefined, true),
    edit: entry => entry.favorite ? favorites.edit(entry.favorite) : editEntry(entry),
    menu: () => listRef.current?.showSelectedMenu((entry, at) =>
      entry.favorite ? menuFor(entry.favorite, at) : showCardMenu(entry, at)),
    openFavorites: () => {
      if (panel.kind !== "favorites") toggleFavorites();
    },
    focusSearch: (selection) => {
      if (preview.fromFavorites) hidePreview();
      if (!favoritesRef.current?.focusSearchIfWithin(selection)) searchRef.current?.focus(selection);
    },
    searchPending: () => !canPublishHistory() || isSearchPending(listReady),
    flushSearch,
    isSearchComposing: (inSearch) => inSearch ? liveSearch.isComposing() : favoritesRef.current?.isSearchComposing() === true,
    dismiss,
    ...windowClose,
    settingFixedPosition,
    panel: panel.kind,
    blocked: showSettings || settingFixedPosition,
    batchCount: batchItems.length,
    canSelectAll: settled && items.length > 0,
    startBatchSelectAll,
    toggleSelectAll,
    requestBatchDelete,
  });

  const shellStyle = useWindowPresentation(ready, panel.listWidth !== null, Number(values["app.glass_level"] ?? 35));
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const shows = createPanelShows((show, reset) => {
      if (reset) {
        const dialogOpen = hasOpenDialog();
        setTypeFilter(null);
        listRef.current?.resetForShow(show);
        if (!dialogOpen && sequentialActiveRef.current && !showSettingsRef.current && !editRef.current) openQueuePanel();
      }
      publishHistoryRef.current = true;
      // 固定的窗口可能只是被别的窗口遮住，搜索和筛选照样保留。
      setLongHidden(clearSearchAfterLongHide(windowPinnedRef.current ? null : hiddenAt.current, clearSearchAndFilters));
      hiddenAt.current = null;
      showPendingPasteNotice();
      reviseVisibility((revision) => revision + 1);
      setHistoryShow(show);
    }, () => {
      publishHistoryRef.current = false;
      hiddenAt.current ??= Date.now();
    }, focusOnShow);
    const onVisibilityChange = () => shows.visibilityChanged(document.visibilityState === "visible");
    document.addEventListener("visibilitychange", onVisibilityChange);
    onVisibilityChange();
    const subscriptions = [
      listen("clipboard-shown", () => shows.shown(consumeRestore())),
      listen("clipboard-search-requested", shows.searchRequested),
      listen("clipboard-hidden", () => {
        shows.hidden();
        searchReset.hidden();
      }),
      listen("side-panel-collapsed", () => {
        if (editRef.current?.deferCollapse() || deferCollapse()) return;
        collapsed();
        resetPreview();
        setEditing(null);
        setBatchItems([]);
      }),
    ];
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      shows.dispose();
      subscriptions.forEach((subscription) => void subscription.then((off) => off()));
    };
  }, [clearSearchAndFilters, collapsed, consumeRestore, deferCollapse, focusOnShow, openQueuePanel, resetPreview, searchReset, showPendingPasteNotice, windowPinnedRef]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let alive = true;
    invoke<TranslationConfig>("get_translation_config").then((config) => {
      if (alive) setTranslationConfig(config);
    }).catch(() => {
      if (alive) setTranslationConfig(null);
    });
    return () => { alive = false; };
  }, []);

  const clearHistory = () => {
    openConfirm({
      title: t("clear_confirm_title"),
      message: t("clear_confirm_message"),
      danger: true,
      confirmLabel: t("clear_confirm_ok"),
      onConfirm: () => {
        closeConfirm();
        invoke<PendingHistoryDeletion | null>("clear_clipboard_history").then(recordDeletion)
          .catch(() => pushToast(t("clear_failed"), 3000));
      },
    });
  };

  const resetSettings = () => {
    openConfirm({
      title: t("reset_defaults"),
      message: t("reset_confirm"),
      danger: true,
      confirmLabel: t("reset_ok"),
      onConfirm: () => {
        closeConfirm();
        invoke("reset_settings")
          .then(() => {
            mirrorAppearance("system");
            window.location.reload();
          })
          .catch((error) => pushToast(t("reset_failed") + String(error), 3000));
      },
    });
  };

  const beginFixedPosition = () => {
    invoke("begin_fixed_position_setup").catch(console.error);
    setSettingFixedPosition(true);
  };

  const batchIds = useMemo(() => new Set(batchItems.map((item) => item.id)), [batchItems]);

  // No highlighted card in batch mode: it would look ticked.
  const cardSelection = useMemo(() => ({ batchMode, batchIds }), [batchMode, batchIds]);
  const allSelected = useMemo(() => allVisibleSelected(batchItems, items), [batchItems, items]);

  // Stable between keystrokes in the search box, so typing doesn't re-render the list.
  const favoriteCount = favorites.matches?.count ?? 0;
  const noHistory = settled && items.length === 0;
  const renderItem = useCallback(
    (item: PreviewEntry, index: number, selection: CardSelection) => item.favorite ? (
      <FavoriteSearchResult
        item={item.favorite}
        t={t}
        query={search}
        index={index}
        count={favoriteCount}
        noHistory={noHistory}
        selected={!preview.fromFavorites && item === selection.selectedItem}
        shortcutNumber={showShortcutBadges && index < 9 ? index + 1 : undefined}
        onViewAll={favorites.viewAll}
        onPaste={pasteItem}
        onMenu={menuFor}
      />
    ) : (
      <ClipboardCard
        item={item}
        t={t}
        selected={!preview.fromFavorites && item === selection.selectedItem}
        batchMode={selection.batchMode}
        batchChecked={selection.batchIds.has(item.id)}
        shortcutNumber={showShortcutBadges && index < 9 ? index + 1 : undefined}
        onPaste={paste}
        onToggleBatch={toggleBatch}
        onContextMenu={showCardMenu}
        onEdit={editEntry}
        onTogglePin={togglePin}
        onDelete={deleteEntry}
        onPasteAsText={pasteImageTextEntry}
        onTranslate={canTranslate ? translateEntry : undefined}
        searchTerm={search}
      />
    ),
    [
      canTranslate,
      deleteEntry,
      editEntry,
      favoriteCount,
      favorites.viewAll,
      menuFor,
      noHistory,
      paste,
      pasteItem,
      pasteImageTextEntry,
      preview.fromFavorites,
      search,
      showCardMenu,
      showShortcutBadges,
      t,
      toggleBatch,
      togglePin,
      translateEntry,
    ]
  );
  const loadMoreItems = useCallback(() => void loadMore(), [loadMore]);

  if (!ready) return <div className="app-shell" />;

  return (
    <div className="app-shell" style={shellStyle}>
      <div className="app-main" style={panel.listWidth ? { flex: `0 0 ${panel.listWidth}px` } : undefined}>
        <AppHeader
          t={t}
          showSettings={showSettings}
          isWindowPinned={isWindowPinned}
          pinMode={pinMode}
          favoritesOpen={panel.kind === "favorites"}
          sequentialActive={sequentialActive}
          sequentialCount={queue.items.length}
          sequentialHotkey={sequentialHotkey}
          updateAvailable={updateStatus?.available}
          onBack={leaveSettings}
          onToggleFavorites={toggleFavorites}
          onToggleSequential={sequentialActive ? stopSequential : () => void invoke("start_sequential_session").catch(sequentialFailed)}
          onTogglePinned={togglePinned}
          onSelectPinMode={(mode) => selectPinMode(mode, true)}
          onCloseWindow={windowClose.requestCloseWindow}
          onClearHistory={clearHistory}
          onOpenSettings={openSettings}
          pauseLabels={recordingPause?.paused ? undefined : trayTranslations[settings.language]}
          onPause={(minutes) => void invoke("pause_recording", { durationMinutes: minutes })
            .catch(() => pushToast(t("pause_failed"), 3000))}
        />

        {recordingPause && (recordingPause.paused || recordingPause.saveFailed) && (
          <RecordingPauseBanner
            t={t}
            status={recordingPause}
            onResume={() => void invoke("resume_recording").catch((error) => pushToast(t("save_failed") + formatError(error, t), 3000))}
          />
        )}
        <ClipboardAccessBanner show={historyShow} t={t} pushToast={pushToast} />
        <UpdateBanner t={t} status={updateStatus} showSettings={showSettings}
          onView={updates.openDialog} onDismiss={updates.dismiss} />

        {showSettings ? (
          <SettingsPage
            show={historyShow}
            settings={settings}
            updates={updates}
            ignoredApps={ignoredApps}
            openConfirm={openConfirm}
            closeConfirm={closeConfirm}
            pinMode={pinMode}
            onSelectPinMode={(mode) => selectPinMode(mode, false)}
            translationConfig={translationConfig}
            onTranslationSaved={setTranslationConfig}
            pushToast={pushToast}
            onSetFixedPosition={beginFixedPosition}
            onResetSettings={resetSettings}
          />
        ) : (
          <>
            <div className="list-toolbar">
              <HistoryFilters filters={filters} t={t} locale={settings.language}>
                <HistorySearchBox
                  ref={searchRef}
                  t={t}
                  liveSearch={liveSearch}
                  onClear={clearSearch}
                />
              </HistoryFilters>
              <TypeTabs t={t} value={typeFilter} onChange={setTypeFilter} />
            </div>
            {loadFailed && <div role="alert" className="history-load-error">
              {t("history_load_failed")} <button type="button" className="link-button" onClick={() => void refetch(true)}>{t("history_retry")}</button>
            </div>}
            <div
              className="list-area"
              {...(import.meta.env.DEV && "__DEWCLIP_HISTORY_DIAGNOSTICS__" in window ? {
                "data-history-items": items.length,
                "data-history-ready": readyForViewport && !searchPending,
              } : {})}
            >
              <ClipboardList
                ref={listRef}
                t={t}
                items={favorites.rows}
                loaded={loaded}
                searching={search.length > 0 || typeFilter !== null}
                onShowAll={showAll}
                onClearFilters={isFiltering ? clearFilters : undefined}
                hasMore={hasMore}
                loading={loading}
                show={historyShow}
                queryReady={listReady && !searchPending}
                historySelection={selection}
                selection={cardSelection}
                onLoadMore={loadMoreItems}
                renderItem={renderItem}
              />
            </div>
            {historyUndo.notice && <HistoryUndo t={t} deletion={historyUndo.notice} onUndo={historyUndo.undo} />}
          </>
        )}
      </div>

      {panel.kind && (
        <aside className="side-panel">
          {panels.favoritesMounted && (
            <FavoritesPanel hidden={panel.kind !== "favorites"} requestRemoval={requestRemoval}
              library={favorites.library}
              request={favorites.request}
              ref={favoritesRef}
              t={t}
              pushToast={pushToast}
              {...pasteCallbacks}
              onEditingChange={setFavoriteEditing}
              onPreviewChange={preview.fromFavorites ? preview.setFavorite : undefined}
              onPreviewMissing={preview.missing}
              onClosePreview={hidePreview}
              onNavigate={model.preferSelection}
            />
          )}
          {panel.kind === "edit" && editing && (
            <EditPanel
              ref={editRef}
              isComposing={windowClose.isComposing}
              onRestore={panels.restore}
              key={`${editing.id}:${editing.created_at ?? 0}`}
              t={t}
              entry={editing}
              deleteAfterPaste={deleteAfterPaste}
              moveToTopAfterPaste={moveToTopAfterPaste}
              pushToast={pushToast}
              {...pasteCallbacks}
              onClose={closeSidePanel}
            />
          )}
          {panel.kind === "translate" && editing && translationConfig && (
            <TranslatePanel
              ref={translateRef}
              key={`${editing.id}:${editing.created_at ?? 0}`}
              t={t}
              entry={editing}
              config={translationConfig}
              deleteAfterPaste={deleteAfterPaste}
              moveToTopAfterPaste={moveToTopAfterPaste}
              pushToast={pushToast}
              {...pasteCallbacks}
              onClose={closeSidePanel}
            />
          )}
          {panel.kind === "preview" && previewEntry && (
            <PreviewPanel key={`${previewEntry.favorite ? "favorite" : "history"}:${previewEntry.id}:${previewEntry.created_at ?? 0}`}
              ref={preview.panelRef} t={t} entry={previewEntry} query={preview.query} onSelection={onSelection} />
          )}
          {panel.kind === "queue" && sequentialActive && (
            <QueuePanel
              t={t}
              kind={queue.kind}
              items={queue.items}
              hotkey={sequentialHotkey}
              onReorder={(queueIds) => void invoke("reorder_sequential_queue", { queueIds }).catch(sequentialFailed)}
              onRemove={(queueId) => void invoke("remove_sequential_entry", { queueId }).catch(sequentialFailed)}
              onClear={() => void invoke("clear_sequential_queue").catch(sequentialFailed)}
              onStopCollecting={() => void invoke("stop_sequential_collection").catch(sequentialFailed)}
              onEnd={stopSequential}
              onPaste={() => void invoke("paste_next_step").catch(sequentialFailed)}
            />
          )}
          {panel.kind === "batch" && (
            <BatchPanel
              t={t}
              items={batchItems}
              allVisibleSelected={allSelected}
              canSelectAll={settled && items.length > 0}
              hasMore={hasMore}
              deleting={batchDeleting}
              onPastingChange={(pasting) => { batchPastingRef.current = pasting; }}
              onToggleSelectAll={toggleSelectAll}
              onDeleteSelected={requestBatchDelete}
              onReorder={setBatchItems}
              onRemove={toggleBatch}
              deleteAfterPaste={deleteAfterPaste}
              moveToTopAfterPaste={moveToTopAfterPaste}
              {...pasteCallbacks}
              onNotice={showPasteNotice}
              onStartSequential={startSequentialFromBatch}
              onClose={closeSidePanel}
            />
          )}
        </aside>
      )}

      {settingFixedPosition && (
        <FixedPositionBanner
          t={t}
          onDone={(saved) => {
            setSettingFixedPosition(false);
            if (saved) pushToast(t("fixed_banner_saved"));
          }}
        />
      )}

      <ToastContainer toasts={toasts} />
      {favoriteDialog && (
        <AddFavoriteDialog
          key={favoriteDialog.handoff?.owner ?? `${favoriteDialog.item.id}:${favoriteDialog.item.created_at}`}
          entry={favoriteDialog.item}
          heading={t(favoriteDialog.headingKey)}
          handoff={favoriteDialog.handoff}
          t={t}
          pushToast={pushToast}
          onClose={closeFavoriteDialog}
        />
      )}
      {dialogRelease && updateStatus && (
        <UpdateDialog
          key={dialogRelease.version}
          t={t}
          currentVersion={updateStatus.currentVersion}
          release={dialogRelease}
          ready={dialogRelease.version === updateStatus.ready?.version}
          download={updateStatus.download}
          incomplete={dialogRelease.version === updates.incompleteVersion}
          preview={updates.installPreview}
          onLater={() => updates.later(dialogRelease.version)}
          onSkip={() => updates.skip(dialogRelease.version)}
          onOpenReleasePage={updates.openReleasePage}
          onDownload={updates.download}
          onInstall={updates.install}
        />
      )}
      <ConfirmDialog
        state={confirmDialog}
        confirmLabel={confirmDialog.confirmLabel ?? t("confirm")}
        cancelLabel={t("cancel")}
        onClose={closeConfirm}
      />
      <PermissionOnboarding
        ready={ready}
        t={t}
        onboardingDone={flag("app.onboarding_done")}
        onDone={() => save("app.onboarding_done", "true")}
        pushToast={pushToast}
      />
    </div>
  );
};

export default App;
