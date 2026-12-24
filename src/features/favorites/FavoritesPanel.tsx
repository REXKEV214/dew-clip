import { forwardRef, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Ref, WheelEvent } from "react";
import { Reorder, useDragControls } from "framer-motion";
import { ReorderList } from "../../shared/components/ReorderList";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { FileText, GripVertical, Pencil, Play, Plus, Search, Trash2, X } from "lucide-react";
import type { FavoriteItem, Translate } from "../../shared/types";
import { isEditableEntry } from "../../shared/lib/clipboardTypes";
import { showNativeMenu, type ModalHandoff, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { RequestItemRemoval } from "../app/useItemRemoval";
import { focusSearchInput, type SearchSelection } from "../app/SearchBox";
import { copyOnlyFailureMessage } from "../app/usePasteActions";
import AppModal from "../../shared/components/AppModal";
import type { PreviewEntry } from "../preview/useSpacePreview";
import { favoriteKey } from "./favoriteKeyboard";
import { useImageThumbnail, useVideoThumbnail } from "../../shared/hooks/useImageThumbnail";
import { useLiveSearch } from "../../shared/hooks/useLiveSearch";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { HighlightedParts } from "../clipboard/HighlightedParts";
import type { UnsavedChangesHandle } from "../app/useWindowClose";
import { fileName, findMatchedFilePath, hasMatch, matchedExcerpt, splitMatches } from "../clipboard/searchHighlight";
import { FAVORITE_TABS, inTab, matchesVisible, mergeOrder, type FavoriteTab } from "./favoriteList";
import { collectSortedTags, MAX_CARD_VISIBLE_TAGS, MAX_TAG_LENGTH, normalizeTag, normalizeTitle } from "./favoriteTags";
import { composing, FavoriteFields, useFavoriteFields } from "./FavoriteFields";
import { FavoriteEditorPreview, moreFiles } from "./FavoriteEditorPreview";

interface FavoritesPanelProps {
  hidden: boolean;
  onPreviewChange?: (entry: PreviewEntry) => void;
  onPreviewMissing?: () => void;
  onClosePreview?: () => void;
  onNavigate?: () => void;
  requestRemoval: RequestItemRemoval;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  onPasteFailed: (error: unknown) => void;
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

const favoritePreview = (item: FavoriteItem): PreviewEntry => ({
  ...item, favorite: true, is_pinned: false, timestamp: item.created_at, html_content: item.html_content ?? undefined,
  content: isEditableEntry(item.content_type) ? item.content : item.paths.join("\n"),
});

const sameFavorite = (item: FavoriteItem, other: FavoriteItem | PreviewEntry | null) =>
  item.id === other?.id && item.created_at === other.created_at;

interface EditorValue {
  title: string;
  tags: string[];
  text: string;
}

const FavoriteMedia = ({ item, t, hasTitle, query }: {
  item: FavoriteItem; t: Translate; hasTitle: boolean; query: string;
}) => {
  const { path, parts } = findMatchedFilePath(item.paths, query);
  const image = useImageThumbnail(item.content_type === "image" ? path : null, true, item.created_at);
  const video = useVideoThumbnail(item.content_type === "video" ? path : null, item.created_at);
  const name = fileName(path);
  const label = (
    <span className="favorite-name" title={name}>{parts ? <HighlightedParts parts={parts} /> : name}</span>
  );
  if (item.content_type === "image") {
    return (
      <span className="favorite-media is-image">
        {image && <img className="favorite-image" src={image} alt="" draggable={false} />}
        {parts && label}
      </span>
    );
  }
  const more = moreFiles(t, item);
  return (
    <span className={`favorite-media${hasTitle ? " has-title" : ""}`}>
      {item.content_type === "video" && (
        <span className="favorite-thumb is-video">
          {video && <img src={video} alt="" draggable={false} />}
          <Play size={12} />
        </span>
      )}
      {item.content_type === "file" && <FileText size={20} className="favorite-file-icon" />}
      {label}
      {more && <span className="card-file-more">{more}</span>}
    </span>
  );
};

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
  const textMatch = isText && searching
    ? matchedExcerpt(item.preview, query) ?? matchedExcerpt(item.content, query)
    : null;
  const tagParts = tags.map((tag) => ({ tag, parts: splitMatches(tag, query) }));
  // Make a match visible even when its tag was behind the overflow pill.
  if (searching) tagParts.sort((a, b) => Number(hasMatch(b.parts)) - Number(hasMatch(a.parts)));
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
          <div className="favorite-body">
            {hasTitle && (
              <span className="favorite-item-title" title={title}>
                <HighlightedParts parts={splitMatches(title, query)} />
              </span>
            )}
            {isText ? (
              <span
                className={`favorite-text${item.content_type === "code" ? " is-code" : ""}${hasTitle ? " has-title" : ""}`}
              >
                {textMatch ? <HighlightedParts parts={textMatch} /> : item.preview || item.content}
              </span>
            ) : (
              <FavoriteMedia item={item} t={t} hasTitle={hasTitle} query={query} />
            )}
            {hasTags && (
              <span className="favorite-card-tags" aria-label={tags.join(", ")}>
                {tagParts.slice(0, MAX_CARD_VISIBLE_TAGS).map(({ tag, parts }) => (
                  <span key={tag} className="favorite-card-tag" title={tag}>
                    <HighlightedParts parts={parts} />
                  </span>
                ))}
                {tags.length > MAX_CARD_VISIBLE_TAGS && (
                  <span className="favorite-card-tag is-more" title={tagParts.slice(MAX_CARD_VISIBLE_TAGS).map(({ tag }) => tag).join(", ")}>
                    +{tags.length - MAX_CARD_VISIBLE_TAGS}
                  </span>
                )}
              </span>
            )}
          </div>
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
  t, pushToast, onPasteFailed, onEditingChange, hidden, requestRemoval, onPreviewChange, onPreviewMissing, onClosePreview, onNavigate,
}, ref) => {
  const [items, setItems] = useState<FavoriteItem[]>([]);
  const [adding, setAdding] = useState(false);
  const [selectedItem, setSelectedItem] = useState<FavoriteItem | null>(null);
  const [rename, setRename] = useState<{ old: string; draft: string } | null>(null);
  const [tab, setTab] = useState<FavoriteTab>("text");
  const [editingId, setEditingId] = useState<number | null>(null);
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

  const refreshRevision = useRef(0);
  const refresh = useCallback(async () => {
    const revision = ++refreshRevision.current;
    const latest = await invoke<FavoriteItem[]>("list_favorites");
    if (refreshRevision.current === revision) setItems(latest);
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const reload = () => void refresh().catch(console.error);
    reload();
    const subscription = listen("favorites-changed", reload);
    return () => void subscription.then((off) => off());
  }, [refresh]);

  // Suggestions in the editor come from both tabs; the filter bar from this one.
  const allTags = useMemo(() => collectSortedTags(items), [items]);
  const tabTags = useMemo(() => collectSortedTags(items.filter((item) => inTab(item, tab))), [items, tab]);
  // The row being edited stays visible while its editor is open, even when a
  // filter change would hide it, so unsaved edits are never lost.
  const visible = useMemo(() => items.filter(
    (item) => matchesVisible(item, tab, selectedTag, query) || (item.id === editingId && inTab(item, tab))
  ), [items, tab, selectedTag, query, editingId]);
  const isEditing = adding || editingId !== null;
  const selected = visible.findIndex(item => sameFavorite(item, selectedItem));
  const current = visible[selected];
  const wasHidden = useRef(hidden);
  useLayoutEffect(() => {
    onNavigate?.();
  }, [onNavigate, query, tab, selectedTag]);
  useLayoutEffect(() => {
    if (!hidden || !onPreviewChange) return;
    if (current) onPreviewChange(favoritePreview(current));
    else onPreviewMissing?.();
  }, [hidden, current, onPreviewChange, onPreviewMissing]);
  useLayoutEffect(() => {
    const returnToSearch = wasHidden.current && document.activeElement?.classList.contains("searchbox-input");
    wasHidden.current = hidden;
    if (!hidden && !returnToSearch) panelRef.current?.focus({ preventScroll: true });
  }, [hidden]);

  // A tag with nothing left under it in this tab falls back to 全部. Not while
  // it is being renamed: the list can refresh before the rename resolves, and
  // dropping the tag would unmount the button the dialog returns focus to.
  useEffect(() => {
    if (rename === null && selectedTag !== null && !tabTags.includes(selectedTag)) setSelectedTag(null);
  }, [rename, selectedTag, tabTags]);

  // The row being edited was deleted elsewhere (or its tab was left).
  useEffect(() => {
    if (editingId !== null && !visible.some((item) => item.id === editingId)) setEditingId(null);
  }, [editingId, visible]);

  useEffect(() => {
    onEditingChange?.(isEditing);
  }, [isEditing, onEditingChange]);

  useEffect(() => () => onEditingChange?.(false), [onEditingChange]);

  /** Closes the editor and gives focus back to what opened it. */
  const closeEditor = useCallback(() => {
    const editedId = editingId;
    setAdding(false);
    setEditingId(null);
    requestAnimationFrame(() => {
      const target =
        editedId === null
          ? addButtonRef.current
          : panelRef.current?.querySelector<HTMLElement>(`[data-favorite-edit="${editedId}"]`);
      (target ?? searchInputRef.current)?.focus({ preventScroll: true });
    });
  }, [editingId]);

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
      return item ? favoritePreview(item) : null;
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
    setEditingId(null);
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

  const pasteItem = (item: FavoriteItem, plain = false, copyOnly = false) =>
    void invoke("paste_favorite", { id: item.id, createdAt: item.created_at, plain, copyOnly })
      .then(() => { if (copyOnly) pushToast(t("copied_to_clipboard")); })
      .catch(error => {
        if (String(error).includes("favorite_changed")) pushToast(t("favorite_item_changed"), 3000);
        else if (copyOnly) pushToast(copyOnlyFailureMessage(error, t), 3000);
        else onPasteFailed(error);
      });

  const editItem = (item: FavoriteItem) => {
    if (hidden) onClosePreview?.();
    setAdding(false);
    setEditingId(item.id);
  };
  const deleteItem = (item: FavoriteItem, handoff?: ModalHandoff) => requestRemoval("favorite", () => {
    void invoke("delete_favorite", { id: item.id, createdAt: item.created_at }).catch(error =>
      pushToast(String(error).includes("favorite_changed") ? t("favorite_item_changed") : t("delete_failed") + String(error), 3000));
  }, handoff);

  const menuFor = (item: FavoriteItem, anchor?: Element | null) => {
    const menu: NativeMenuItem[] = [{ text: t("paste_action"), action: () => pasteItem(item) }];
    if (isEditableEntry(item.content_type)) menu.push({ text: t("paste_plain_action"), action: () => pasteItem(item, true) });
    menu.push({ text: t("copy_action"), action: () => pasteItem(item, false, true) },
      { text: t("edit"), action: () => editItem(item) });
    if (item.paths.length || item.content_type === "url") {
      menu.push({ text: t("open"), action: () => void invoke("open_content", {
        id: 0, contentType: item.content_type, content: item.paths.length ? item.paths.join("\n") : item.content,
      }).catch(error => pushToast(t("open_failed") + String(error), 3000)) });
    }
    if (item.paths.length) menu.push({ text: t("reveal_files"), action: () =>
      void invoke("reveal_local_files", { paths: item.paths }).catch(error =>
        pushToast(t(String(error).includes("file_missing") ? "file_missing" : "reveal_failed"), 3000)) });
    menu.push({ text: t("delete"), modalAction: handoff => { deleteItem(item, handoff); return true; } });
    const bounds = anchor?.getBoundingClientRect();
    void showNativeMenu(menu, bounds && { x: bounds.right, y: bounds.top });
  };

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
    else if (action.type === "menu") menuFor(item, hidden ? panelRef.current?.parentElement : row());
    else pasteItem(item, action.type === "plain", action.type === "copy");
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
            setEditingId(null);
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
            .then(() => refresh().catch(console.error))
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
                editing={editingId === item.id}
                existingTags={allTags}
                editorRef={editingId === item.id ? editorRef : undefined}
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
