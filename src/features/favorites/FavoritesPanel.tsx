import { forwardRef, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Ref, WheelEvent } from "react";
import { Reorder, useDragControls } from "framer-motion";
import { ReorderList } from "../../shared/components/ReorderList";
import { invoke } from "@tauri-apps/api/core";
import { GripVertical, Pencil, Plus, Search, Trash2, X } from "lucide-react";
import type { FavoriteItem, Translate } from "../../shared/types";
import { isEditableEntry } from "../../shared/lib/clipboardTypes";
import type { RequestItemRemoval } from "../app/useItemRemoval";
import { focusSearchInput, type SearchSelection } from "../app/SearchBox";
import AppModal from "../../shared/components/AppModal";
import type { PreviewEntry } from "../preview/useSpacePreview";
import { favoriteKey } from "./favoriteKeyboard";
import { useLiveSearch } from "../../shared/hooks/useLiveSearch";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import type { UnsavedChangesHandle } from "../app/useWindowClose";
import { FAVORITE_TABS, favoritePreview, inTab, matchesFavoriteSearch, matchesVisible, mergeOrder, type FavoriteTab } from "./favoriteList";
import { collectSortedTags, MAX_TAG_LENGTH, normalizeTag, normalizeTitle } from "./favoriteTags";
import { composing, FavoriteFields, useFavoriteFields } from "./FavoriteFields";
import { FavoriteEditorPreview } from "./FavoriteEditorPreview";
import { FavoriteContent } from "./FavoriteContent";
import { useFavoriteActions } from "./useFavoriteActions";
import type { PasteCallbacks } from "../app/usePasteActions";
import type { FavoritePanelRequest, useFavoriteLibrary } from "./useFavoriteSearch";

interface FavoritesPanelProps extends PasteCallbacks {
  library: ReturnType<typeof useFavoriteLibrary>;
  request?: FavoritePanelRequest | null;
  hidden: boolean;
  onPreviewChange?: (entry: PreviewEntry) => void;
  onPreviewMissing?: () => void;
  onClosePreview?: () => void;
  onNavigate?: () => void;
  requestRemoval: RequestItemRemoval;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  /** Tells the app an editor is open, so the list's keys stay off. */
  onEditingChange?: (editing: boolean) => void;
}

export interface FavoritesPanelHandle extends UnsavedChangesHandle {
  isSaving: () => boolean;
  focusSearchIfWithin: (selection: SearchSelection) => boolean;
  isSearchComposing: () => boolean;
  previewAtFocus: (hoveredId?: string) => PreviewEntry | null | undefined;
  selectPreview: (entry: PreviewEntry) => boolean;
  handlePreviewKey: (event: KeyboardEvent, entry: PreviewEntry) => void;
  /** Esc: close the editor or clear the search before closing the panel. */
  dismiss: () => boolean;
}

type EditorMode = "text" | "media";

const sameFavorite = (item: FavoriteItem, other: FavoriteItem | PreviewEntry | null) =>
  item.id === other?.id && item.created_at === other.created_at;

interface EditorValue {
  title: string;
  tags: string[];
  text: string;
}

/** Add or edit a favorite in place: title, tags and, for text, the text. */
const FavoriteEditor = ({
  ref,
  t,
  mode,
  item,
  initialTitle,
  initialTags,
  initialText,
  initialFocus,
  existingTags,
  saving,
  pushToast,
  onSave,
  onCancel,
}: {
  ref?: Ref<UnsavedChangesHandle>;
  t: Translate;
  mode: EditorMode;
  item?: FavoriteItem;
  initialTitle: string;
  initialTags: string[];
  initialText: string;
  initialFocus: "title" | "content";
  existingTags: string[];
  saving: boolean;
  pushToast: (message: string, duration?: number) => void;
  onSave: (value: EditorValue) => void;
  onCancel: () => void;
}) => {
  const fields = useFavoriteFields(initialTitle, initialTags, existingTags, t, pushToast);
  const { title, tags, tagDraft, tagInputRef, atLimit, commitDraft } = fields;
  const [text, setText] = useState(initialText);
  const initial = useRef({ title: normalizeTitle(initialTitle), tags: initialTags, text: initialText }).current;
  useImperativeHandle(ref, () => ({
    hasUnsavedChanges: () =>
      (item ? normalizeTitle(title) !== initial.title : title.trim() !== "") ||
      (mode === "text" && (item ? text !== initial.text : text.trim() !== "")) ||
      tagDraft.trim() !== "" ||
      tags.length !== initial.tags.length ||
      tags.some((tag, index) => tag !== initial.tags[index]),
  }));
  const textAreaRef = useRef<HTMLTextAreaElement>(null);

  const canSave = !saving && (mode === "media" || text.trim().length > 0);

  const submit = () => {
    if (!canSave) return;
    const finalTags = commitDraft();
    if (!finalTags) return;
    onSave({ title: normalizeTitle(title), tags: finalTags, text });
  };

  const focusAfterTags = () => {
    if (mode === "text") textAreaRef.current?.focus();
  };

  return (
    <div
      className="favorite-editor"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        if (composing(event)) return;
        if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
          event.preventDefault();
          submit();
        }
      }}
    >
      {mode === "media" && item && <FavoriteEditorPreview item={item} t={t} />}

      <FavoriteFields
        fields={fields}
        t={t}
        disabled={saving}
        autoFocus={initialFocus === "title"}
        onTitleEnter={() => {
          if (atLimit) focusAfterTags();
          else tagInputRef.current?.focus();
        }}
        onEmptyTagEnter={focusAfterTags}
      />

      {mode === "text" && (
        <textarea
          ref={textAreaRef}
          autoFocus={initialFocus === "content"}
          className="glass-field favorite-textarea"
          placeholder={t("favorites_placeholder")}
          aria-label={t("favorites_content_label")}
          value={text}
          disabled={saving}
          onChange={(event) => setText(event.target.value)}
        />
      )}

      <div className="favorite-editor-actions">
        <button type="button" className="glass-button is-compact" disabled={saving} onClick={onCancel}>
          {t("cancel")}
        </button>
        <button type="button" className="glass-button is-compact is-primary" disabled={!canSave} onClick={submit}>
          {t("save")}
        </button>
      </div>
    </div>
  );
};

export const FavoriteRow = ({
  editorRef,
  item,
  t,
  query,
  editing,
  existingTags,
  saving,
  pushToast,
  onPaste,
  onEdit,
  onSaveEdit,
  onCancelEdit,
  onDelete,
  onDragEnd, selected, onContextMenu, onFocus,
}: {
  editorRef?: Ref<UnsavedChangesHandle>;
  item: FavoriteItem;
  t: Translate;
  query: string;
  editing: boolean;
  existingTags: string[];
  saving: boolean;
  pushToast: (message: string, duration?: number) => void;
  onPaste: () => void;
  onEdit: () => void;
  onSaveEdit: (mode: EditorMode, value: EditorValue) => void;
  onCancelEdit: () => void;
  onDelete: () => void;
  onDragEnd: () => void;
  selected?: boolean;
  onContextMenu?: () => void;
  onFocus?: () => void;
}) => {
  const dragControls = useDragControls();
  const isText = isEditableEntry(item.content_type);
  const mode: EditorMode = isText ? "text" : "media";
  const title = item.title?.trim() ?? "";
  const tags = item.tags ?? [];
  const hasTitle = title.length > 0;
  const hasTags = tags.length > 0;
  const searching = query !== "";
  return (
    <Reorder.Item
      value={item}
      dragListener={false}
      dragControls={dragControls}
      onDragEnd={onDragEnd}
      className={`favorite-row${selected ? " is-selected" : ""}`}
      data-favorite-id={item.id}
      tabIndex={-1}
      onFocus={onFocus}
      onContextMenu={event => {
        if (editing || !onContextMenu) return;
        event.preventDefault();
        onContextMenu();
      }}
      whileDrag={{ scale: 1.02 }}
    >
      {editing ? (
        <FavoriteEditor
          ref={editorRef}
          t={t}
          mode={mode}
          item={item}
          initialTitle={title}
          initialTags={tags}
          initialText={item.content}
          initialFocus="title"
          existingTags={existingTags}
          saving={saving}
          pushToast={pushToast}
          onSave={(value) => onSaveEdit(mode, value)}
          onCancel={onCancelEdit}
        />
      ) : (
        <div
          className={`favorite-item${item.content_type === "image" ? " is-image" : ""}${hasTitle ? " has-title" : ""}${hasTags ? " has-tags" : ""}`}
          onClick={onPaste}
        >
          {!searching && (
            <span
              className="favorite-grip"
              title={t("favorites_drag")}
              onClick={(event) => event.stopPropagation()}
              onPointerDown={(event) => {
                event.preventDefault();
                dragControls.start(event);
              }}
            >
              <GripVertical size={14} />
            </span>
          )}
          <FavoriteContent item={item} t={t} query={query} />
          <span className="favorite-actions">
            <button
              type="button"
              className="card-action"
              title={t("edit")}
              aria-label={t("edit")}
              data-favorite-edit={item.id}
              onClick={(event) => {
                event.stopPropagation();
                onEdit();
              }}
            >
              <Pencil size={12} />
            </button>
            <button
              type="button"
              className="card-action is-danger"
              title={t("delete")}
              aria-label={t("delete")}
              onClick={(event) => {
                event.stopPropagation();
                onDelete();
              }}
            >
              <Trash2 size={12} />
            </button>
          </span>
        </div>
      )}
    </Reorder.Item>
  );
};

const FavoritesPanel = forwardRef<FavoritesPanelHandle, FavoritesPanelProps>(({
  library, request,
  t, pushToast, afterPaste, onPasteFailed, onEditingChange, hidden, requestRemoval, onPreviewChange, onPreviewMissing, onClosePreview, onNavigate,
}, ref) => {
  const { items, setItems, refresh } = library;
  const [adding, setAdding] = useState(false);
  const [selectedItem, setSelectedItem] = useState<FavoriteItem | null>(null);
  const [rename, setRename] = useState<{ old: string; draft: string } | null>(null);
  const [tab, setTab] = useState<FavoriteTab>("text");
  const [editing, setEditing] = useState<FavoriteItem | null>(null);
  const [selectedTag, setSelectedTag] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const editorRef = useRef<UnsavedChangesHandle>(null);
  const [overflow, setOverflow] = useState({ left: false, right: false });
  const search = useLiveSearch(0);
  const query = search.search;
  const searching = query !== "";
  const searchLabel = t("favorites_search_placeholder");
  const panelRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const addButtonRef = useRef<HTMLButtonElement>(null);
  const tagBarRef = useRef<HTMLDivElement>(null);
  const orderRef = useRef(items);
  orderRef.current = items;

  // Suggestions in the editor come from both tabs; the filter bar from this one.
  const allTags = useMemo(() => collectSortedTags(items), [items]);
  const tabTags = useMemo(() => collectSortedTags(items.filter((item) => inTab(item, tab))), [items, tab]);
  const { visible, tabCounts } = useMemo(() => {
    const tabCounts = { text: 0, media: 0 };
    const visible = items.filter(item => {
      const matches = matchesFavoriteSearch(item, query);
      if (query && matches) tabCounts[inTab(item, "text") ? "text" : "media"]++;
      // 筛选条件改变时，保留正在编辑的行和未保存的文字。
      if (sameFavorite(item, editing)) return inTab(item, tab);
      return matches && matchesVisible(item, tab, selectedTag);
    });
    return { visible, tabCounts };
  }, [items, tab, selectedTag, query, editing]);
  const isEditing = adding || editing !== null;
  const selected = visible.findIndex(item => sameFavorite(item, selectedItem));
  const current = visible[selected];
  const wasHidden = useRef(hidden);
  useLayoutEffect(() => {
    onNavigate?.();
  }, [onNavigate, query, tab, selectedTag]);
  useLayoutEffect(() => {
    if (!hidden || !onPreviewChange) return;
    if (current) onPreviewChange(favoritePreview(current, query));
    else onPreviewMissing?.();
  }, [hidden, current, query, onPreviewChange, onPreviewMissing]);
  useLayoutEffect(() => {
    const returnToSearch = wasHidden.current && document.activeElement?.classList.contains("searchbox-input");
    wasHidden.current = hidden;
    if (!hidden && !returnToSearch) panelRef.current?.focus({ preventScroll: true });
  }, [hidden]);

  const handled = useRef<FavoritePanelRequest | null>(null);
  useLayoutEffect(() => {
    if (!request || hidden || handled.current === request) return;
    handled.current = request;
    setAdding(false);
    setSelectedTag(null);
    setSelectedItem(request.edit ?? null);
    setEditing(request.edit ?? null);
    setTab(request.tab);
    search.endComposition(request.query);
    if (!request.edit) {
      const list = panelRef.current?.querySelector(".panel-scroll");
      if (list) list.scrollTop = 0;
      searchInputRef.current?.focus({ preventScroll: true });
    }
  }, [request, hidden, search]);

  // A tag with nothing left under it in this tab falls back to 全部. Not while
  // it is being renamed: the list can refresh before the rename resolves, and
  // dropping the tag would unmount the button the dialog returns focus to.
  useEffect(() => {
    if (rename === null && selectedTag !== null && !tabTags.includes(selectedTag)) setSelectedTag(null);
  }, [rename, selectedTag, tabTags]);

  // The row being edited was deleted elsewhere (or its tab was left).
  useEffect(() => {
    if (editing && !visible.some(item => sameFavorite(item, editing))) setEditing(null);
  }, [editing, visible]);

  useEffect(() => {
    onEditingChange?.(isEditing);
  }, [isEditing, onEditingChange]);

  useEffect(() => () => onEditingChange?.(false), [onEditingChange]);

  /** Closes the editor and gives focus back to what opened it. */
  const closeEditor = useCallback(() => {
    const editedId = editing?.id ?? null;
    setAdding(false);
    setEditing(null);
    requestAnimationFrame(() => {
      const target =
        editedId === null
          ? addButtonRef.current
          : panelRef.current?.querySelector<HTMLElement>(`[data-favorite-edit="${editedId}"]`);
      (target ?? searchInputRef.current)?.focus({ preventScroll: true });
    });
  }, [editing]);

  const clearSearch = () => {
    search.clear();
    searchInputRef.current?.focus({ preventScroll: true });
  };

  useImperativeHandle(ref, () => ({
    hasUnsavedChanges: () => editorRef.current?.hasUnsavedChanges() ?? false,
    isSaving: () => savingRef.current,
    focusSearchIfWithin: (selection) => {
      if (hidden || !panelRef.current?.contains(document.activeElement)) return false;
      focusSearchInput(searchInputRef.current, selection);
      return true;
    },
    isSearchComposing: () => document.activeElement === searchInputRef.current && search.isComposing(),
    previewAtFocus: (hoveredId) => {
      if (hidden || !panelRef.current) return undefined;
      if (!hoveredId && !panelRef.current.contains(document.activeElement)) return undefined;
      const item = hoveredId ? visible.find(candidate => candidate.id === Number(hoveredId)) : current;
      return item ? favoritePreview(item, query) : null;
    },
    selectPreview: (entry) => {
      const item = visible.find(candidate => sameFavorite(candidate, entry));
      if (!item) return false;
      setSelectedItem(item);
      return true;
    },
    handlePreviewKey: (event, entry) => {
      if (!current || !sameFavorite(current, entry)) {
        event.preventDefault();
        onPreviewMissing?.();
        return;
      }
      handleFavoriteKey(event);
    },
    dismiss: () => {
      if (isEditing) {
        if (!saving) closeEditor();
        return true;
      }
      if (!search.draft && !query && !selectedTag) return false;
      setSelectedTag(null);
      clearSearch();
      return true;
    },
  }));

  const syncTagBarOverflow = useCallback(() => {
    const bar = tagBarRef.current;
    const left = bar !== null && bar.scrollLeft > 1;
    const right = bar !== null && bar.scrollLeft + bar.clientWidth < bar.scrollWidth - 1;
    setOverflow((current) => (current.left === left && current.right === right ? current : { left, right }));
  }, []);

  const hasTagBar = tabTags.length > 0;
  useLayoutEffect(() => syncTagBarOverflow(), [syncTagBarOverflow, tabTags]);

  useEffect(() => {
    const bar = tagBarRef.current;
    if (!hasTagBar || !bar || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(syncTagBarOverflow);
    observer.observe(bar);
    return () => observer.disconnect();
  }, [hasTagBar, syncTagBarOverflow]);

  const handleTagBarWheel = (event: WheelEvent<HTMLDivElement>) => {
    if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
  };

  const pickTag = (tag: string | null, button: HTMLElement) => {
    setSelectedTag(tag);
    button.scrollIntoView({ inline: "nearest", block: "nearest" });
  };

  const switchTab = (id: FavoriteTab) => {
    setTab(id);
    setEditing(null);
    if (id !== "text") setAdding(false);
  };

  const fail = (error: unknown) => pushToast(t("save_failed") + String(error), 3000);

  const finishSaving = () => {
    savingRef.current = false;
    setSaving(false);
  };

  const saveNew = ({ title, tags, text }: EditorValue) => {
    if (savingRef.current) return;
    savingRef.current = true;
    setSaving(true);
    invoke("add_favorite_text", { text, title, tags })
      .then(() => {
        // Keep the new favorite in sight when the filter no longer covers it.
        if (selectedTag !== null && !tags.includes(selectedTag)) setSelectedTag(null);
        closeEditor();
      })
      .catch((error) => {
        if (String(error).includes("favorite_duplicate")) pushToast(t("favorites_duplicate"), 3000);
        else fail(error);
      })
      .finally(finishSaving);
  };

  const saveEdit = (item: FavoriteItem, mode: EditorMode, { title, tags, text }: EditorValue) => {
    if (savingRef.current) return;
    savingRef.current = true;
    setSaving(true);
    const saved =
      mode === "text"
        ? invoke("update_favorite_text", { id: item.id, text, title, tags })
        : invoke("update_favorite_meta", { id: item.id, title, tags });
    saved
      .then(closeEditor)
      .catch(fail)
      .finally(finishSaving);
  };

  const editItem = (item: FavoriteItem) => {
    if (hidden) onClosePreview?.();
    setAdding(false);
    setEditing(item);
  };
  const { pasteItem, deleteItem, menuFor } = useFavoriteActions({
    t, pushToast, afterPaste, onPasteFailed, requestRemoval, editItem,
  });

  const handleFavoriteKey = (event: KeyboardEvent) => {
    if (event.defaultPrevented || isEditing || rename || search.isComposing() || query !== search.draft.trim()) return;
    if (!event.isComposing && event.keyCode !== 229 && (event.key === "ArrowDown" || event.key === "ArrowUp")) onNavigate?.();
    const target = event.target;
    const action = favoriteKey(event, visible.length, selected);
    if (!action || (target instanceof Element && target.closest("button, a, [role=tab]") && !event.metaKey)) return;
    if (action.type === "delete" && target instanceof HTMLInputElement && (target === searchInputRef.current || target.value)) return;
    if (action.type === "copy" && (window.getSelection()?.toString() ||
        (target instanceof HTMLInputElement && target.selectionStart !== target.selectionEnd))) return;
    event.preventDefault();
    const item = visible[action.index];
    const row = () => panelRef.current?.querySelector<HTMLElement>(`[data-favorite-id="${item.id}"]`);
    if (action.type === "select") {
      setSelectedItem(item);
      if (!hidden) row()?.focus();
    } else if (action.type === "delete") deleteItem(item);
    else if (action.type === "edit") editItem(item);
    else if (action.type === "menu") {
      const bounds = (hidden ? panelRef.current?.parentElement : row())?.getBoundingClientRect();
      menuFor(item, bounds && { x: bounds.right, y: bounds.top });
    } else pasteItem(item, action.type === "plain", action.type === "copy");
  };

  return (
    <div className="side-panel-body favorites-panel" tabIndex={-1} ref={panelRef} style={hidden ? { display: "none" } : undefined}
      onKeyDown={event => handleFavoriteKey(event.nativeEvent)}>
      <div className="panel-title" onMouseDown={startWindowDrag}>
        <h2>{t("favorites_title")}</h2>
        <button
          ref={addButtonRef}
          type="button"
          className="glass-button is-compact"
          onClick={() => {
            // Typed favorites are text, so they belong to 常用语.
            setTab("text");
            setEditing(null);
            setAdding(true);
          }}
        >
          <Plus size={13} />
          {t("favorites_add")}
        </button>
      </div>

      <div className="favorite-toolbar">
        <div className="favorite-search">
          <Search size={14} aria-hidden="true" />
          <input
            ref={searchInputRef}
            type="text"
            placeholder={searchLabel}
            aria-label={searchLabel}
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
            value={search.draft}
            onChange={(event) => search.change(event.target.value)}
            onCompositionStart={search.startComposition}
            onCompositionEnd={(event) => search.endComposition(event.currentTarget.value)}
          />
          {search.draft && (
            <button
              type="button"
              title={t("search_clear")}
              aria-label={t("search_clear")}
              onMouseDown={(event) => event.preventDefault()}
              onClick={clearSearch}
            >
              <X size={12} aria-hidden="true" />
            </button>
          )}
        </div>

        <div className="favorite-tabs" role="tablist">
          {FAVORITE_TABS.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              className={`type-tab${tab === id ? " is-active" : ""}`}
              onClick={() => switchTab(id)}
            >
              {t(`favorites_tab_${id}`)}
              {tabCounts[id] > 0 && <span className="favorite-tab-count"> {tabCounts[id]}</span>}
            </button>
          ))}
        </div>

        {hasTagBar && (
          <div
            ref={tagBarRef}
            className={`favorite-tag-bar${overflow.left ? " has-overflow-left" : ""}${overflow.right ? " has-overflow-right" : ""}`}
            role="group"
            aria-label={t("favorites_tag_filter")}
            onWheel={handleTagBarWheel}
            onScroll={syncTagBarOverflow}
          >
            <button
              type="button"
              className={`favorite-tag-pill${selectedTag === null ? " is-active" : ""}`}
              aria-pressed={selectedTag === null}
              onClick={(event) => pickTag(null, event.currentTarget)}
            >
              {t("favorites_tags_all")}
            </button>
            {tabTags.map((tag) => {
              const active = selectedTag === tag;
              return (
                <button
                  key={tag}
                  type="button"
                  className={`favorite-tag-pill${active ? " is-active" : ""}`}
                  aria-pressed={active}
                  title={tag}
                  onClick={(event) => pickTag(active ? null : tag, event.currentTarget)}
                >
                  {tag}
                </button>
              );
            })}
            {selectedTag && <button type="button" className="glass-button is-compact"
              onClick={() => setRename({ old: selectedTag, draft: selectedTag })}>{t("rename_tag")}</button>}
          </div>
        )}
      </div>

      <AppModal open={rename !== null} onClose={() => { if (!savingRef.current) setRename(null); }} ariaLabel={t("rename_tag")}>
        {rename && <form onSubmit={event => {
          event.preventDefault();
          if (savingRef.current) return;
          const name = normalizeTag(rename.draft);
          if (!name) return;
          // normalizeTag cuts long names; say so instead of saving a shorter one.
          if (Array.from(rename.draft.trim()).length > MAX_TAG_LENGTH) {
            pushToast(t("favorite_tag_too_long"), 3000);
            return;
          }
          if (name === rename.old) {
            setRename(null);
            return;
          }
          savingRef.current = true;
          setSaving(true);
          void invoke("rename_favorite_tag", { old: rename.old, new: name })
            .then(refresh)
            .then(() => {
              setSelectedTag(name);
              setRename(null);
            }, error => pushToast(t(String(error).includes("favorite_invalid_tag") ? "favorite_invalid_tag" : "favorite_rename_failed"), 3000))
            .finally(finishSaving);
        }}>
          <h3 className="modal-title">{t("rename_tag")}</h3>
          <label className="modal-field">
            <span className="modal-field-label">{t("tag_name")}</span>
            <input data-autofocus type="text" className="glass-field" value={rename.draft}
              autoComplete="off" autoCorrect="off" spellCheck={false} disabled={saving}
              onFocus={event => event.currentTarget.select()}
              onChange={event => setRename({ ...rename, draft: event.target.value })}
              onKeyDown={event => { if (event.key === "Enter" && composing(event)) event.preventDefault(); }} />
          </label>
          <div className="modal-actions"><button type="button" className="glass-button" disabled={saving}
            onClick={() => setRename(null)}>{t("cancel")}</button>
          <button type="submit" className="glass-button is-primary"
            disabled={saving || !normalizeTag(rename.draft) || normalizeTag(rename.draft) === rename.old}>{t("rename_tag")}</button></div>
        </form>}
      </AppModal>
      <div className="panel-scroll">
        {adding && (
          <FavoriteEditor
            ref={editorRef}
            t={t}
            mode="text"
            initialTitle=""
            initialTags={selectedTag !== null && tabTags.includes(selectedTag) ? [selectedTag] : []}
            initialText=""
            initialFocus="content"
            existingTags={allTags}
            saving={saving}
            pushToast={pushToast}
            onCancel={closeEditor}
            onSave={saveNew}
          />
        )}

        {visible.length === 0 && !adding && searching ? (
          <div className="empty-state">
            <p className="empty-title">{t("favorites_empty_search")}</p>
          </div>
        ) : visible.length === 0 && !adding ? (
          <div className="empty-state">
            <p className="empty-title">{selectedTag ? t("favorites_empty_tag") : t(`favorites_empty_${tab}`)}</p>
            {selectedTag ? (
              <button type="button" className="link-button" onClick={() => setSelectedTag(null)}>
                {t("favorites_show_all")}
              </button>
            ) : (
              <p className="empty-hint">{t(`favorites_empty_hint_${tab}`)}</p>
            )}
          </div>
        ) : (
          <ReorderList
            values={visible}
            onReorder={(reordered) => {
              // While an editor is open the list may show a row outside the
              // filter; reordering then would misplace slots, so it waits.
              if (isEditing || searching) return;
              setItems((all) => mergeOrder(all, tab, selectedTag, reordered));
            }}
            className={`favorite-list${tab === "media" ? " is-media" : ""}${searching ? " is-searching" : ""}`}
          >
            {visible.map((item) => (
              <FavoriteRow
                key={`${item.id}:${item.created_at}`}
                item={item}
                t={t}
                query={query}
                editing={sameFavorite(item, editing)}
                existingTags={allTags}
                editorRef={sameFavorite(item, editing) ? editorRef : undefined}
                saving={saving}
                pushToast={pushToast}
                selected={sameFavorite(item, selectedItem)}
                onFocus={() => setSelectedItem(item)}
                onContextMenu={() => menuFor(item)}
                onPaste={() => pasteItem(item)}
                onEdit={() => editItem(item)}
                onCancelEdit={closeEditor}
                onSaveEdit={(mode, value) => saveEdit(item, mode, value)}
                onDelete={() => deleteItem(item)}
                onDragEnd={() => {
                  if (searching) return;
                  invoke("reorder_favorites", { ids: orderRef.current.map((favorite) => favorite.id) }).catch(fail);
                }}
              />
            ))}
          </ReorderList>
        )}
      </div>
    </div>
  );
});

FavoritesPanel.displayName = "FavoritesPanel";

export default FavoritesPanel;
