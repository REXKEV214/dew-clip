// @vitest-environment happy-dom
import { readFileSync, statSync } from "node:fs";
import { basename, resolve } from "node:path";
import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { ConfirmDialog } from "../../shared/components/Overlays";
import { useLiveSearchController } from "../../shared/hooks/useLiveSearch";
import type { ClipboardEntry, FavoriteItem } from "../../shared/types";
import { HistorySearchBox } from "../app/SearchBox";
import { useHistorySelection } from "../app/useHistorySelection";
import { useItemRemoval } from "../app/useItemRemoval";
import { useOverlays } from "../app/useOverlays";
import { usePasteActions } from "../app/usePasteActions";
import { useSidePanel } from "../app/useSidePanel";
import { useEntryPreview } from "../preview/useEntryPreview";
import PreviewPanel from "../preview/PreviewPanel";
import { usePreviewActions } from "../preview/usePreviewActions";
import { matchFavorites } from "./favoriteList";
import { FavoriteSearchResult } from "./FavoriteSearchResult";
import FavoritesPanel, { type FavoritesPanelHandle } from "./FavoritesPanel";
import { useFavoriteActions } from "./useFavoriteActions";
import { useFavoriteLibrary, useFavoriteResults, useFavoriteSearch } from "./useFavoriteSearch";

function projectItem(path: string, type: string): FavoriteItem {
  const file = statSync(path);
  const content = type === "file" ? resolve(path) : readFileSync(path, "utf8");
  return {
    id: file.ino, created_at: file.birthtimeMs, source_app: "Git", content_type: type,
    title: basename(path), tags: [], content, preview: content.slice(0, 160),
    paths: type === "file" ? [content] : [], sort_order: 0,
  };
}

const readme = projectItem("README.md", "text");
const translated = { ...projectItem("README.zh-CN.md", "rich_text"), tags: ["DewClip"] };
const changelog = { ...projectItem("CHANGELOG.md", "text"), title: "DewClip" };
const plist = { ...projectItem("src-tauri/macos/io.github.rexkev214.dewclip.autostart.plist", "file"), title: "" };
const documents = [readme, plist, translated, changelog];
const history: ClipboardEntry[] = [{
  id: readme.id, created_at: readme.created_at, timestamp: readme.created_at, source_app: readme.source_app,
  content: readme.content, content_type: readme.content_type, preview: readme.preview, is_pinned: false,
}];
const options = { history, search: "dewclip", typeFilter: null, batchMode: false, filtersActive: false };
const t = (key: string) => translations.en[key as TranslationKey];

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

test("title and tag matches precede content and filename hits in panel order", () => {
  expect(matchFavorites(documents, "DewClip", null)).toEqual({ top: [translated, changelog, readme], count: 4, tab: "text" });
  expect(matchFavorites([plist, readme], "dewclip", null).top).toEqual([plist, readme]);
  expect(matchFavorites(documents, "dewclip", "text").top).toEqual([translated, changelog, readme]);
  expect(matchFavorites(documents, "dewclip", "file")).toEqual({ top: [plist], count: 1, tab: "media" });
  expect(matchFavorites(documents, "dewclip autostart", "file").top).toEqual([plist]);
});

type SearchState = Partial<Parameters<typeof useFavoriteResults>[0]> & {
  items?: FavoriteItem[]; loaded?: boolean; historyReady?: boolean;
};
let results: ReturnType<typeof useFavoriteResults>;
let model: ReturnType<typeof useHistorySelection>;
function Search({ items = documents, loaded = true, historyReady = true, ...changes }: SearchState) {
  const props = { ...options, ...changes };
  results = useFavoriteResults(props, items, loaded);
  const query = JSON.stringify([props.typeFilter, props.search, props.filtersActive]);
  model = useHistorySelection(results.rows, query, historyReady && results.ready, props.batchMode);
  return null;
}
const render = (state: SearchState = {}) => act(() => root.render(<Search {...state} />));

test("whichever list finishes first, selection waits for both and survives a favorites refresh", () => {
  render({ historyReady: false });
  expect(model.selection.get()).toBeNull();
  render();
  expect(model.selection.get()).toMatchObject({ source: "favorite", id: translated.id });
  render({ items: [changelog, translated, readme] });
  expect(model.getSelectedIndex()).toBe(1);
  render({ search: "README", items: [], loaded: false });
  expect(model.selection.get()).toBeNull();
  render({ search: "README" });
  expect(model.selection.get()).toMatchObject({ source: "favorite", id: readme.id });
});

test("after the wait a late favorite cannot take selection from the same text in history", async () => {
  render({ items: [], loaded: false });
  expect(model.selection.get()).toBeNull();
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 175)); });
  expect(model.selection.get()).toMatchObject({ source: "history", id: readme.id });
  render({ items: [readme] });
  expect(model.getSelectedIndex()).toBe(1);
  expect(results.rows[1]).toBe(history[0]);
  expect(history).toHaveLength(1);
});

test("empty favorites settle immediately, and batch, filters and blank searches use only the history page", () => {
  render({ items: [] });
  expect(model.selection.get()?.source).toBe("history");
  render();
  expect(results.rows).toHaveLength(4);
  expect(model.getSelectedIndex()).toBe(3);
  render({ batchMode: true });
  expect(results.rows).toBe(history);
  expect(model.selection.get()).toBeNull();
  for (const state of [{ search: "  " }, { filtersActive: true }]) {
    render({ ...state, loaded: false });
    expect(results.ready).toBe(true);
    expect(results.rows).toBe(history);
    expect(model.selection.get()?.source).toBe("history");
  }
});

let main: ReturnType<typeof useFavoriteSearch>;
let preview: ReturnType<typeof useEntryPreview>;
let previewActions: ReturnType<typeof usePreviewActions>;
let actions: ReturnType<typeof useFavoriteActions>;

function documentLibrary() {
  let source = "README.md";
  let library: ReturnType<typeof useFavoriteLibrary>;
  const read = async () => [projectItem(source, "text")];
  function SearchWindow({ search, open }: { search: string; open: boolean }) {
    library = useFavoriteLibrary(Boolean(search), open, read);
    results = useFavoriteResults({ ...options, search }, library.items, library.ready);
    model = useHistorySelection(results.rows, search, results.ready, false);
    const { pushToast, openConfirm, closeConfirm } = useOverlays(t);
    const requestRemoval = useItemRemoval(t, openConfirm, closeConfirm);
    return open && <FavoritesPanel hidden={false} t={t} library={library}
      requestRemoval={requestRemoval} afterPaste={() => {}} onPasteFailed={console.error} pushToast={pushToast} />;
  }
  return {
    setSource: (path: string) => { source = path; },
    render: (search: string, open = false) => act(async () => root.render(<SearchWindow search={search} open={open} />)),
    refresh: () => act(async () => { await library.refresh(); }),
  };
}

test("a failed first read releases history and retries when the favorites panel opens, not on each keystroke", async () => {
  const files = documentLibrary();
  files.setSource("README.md/unavailable");
  await files.render("dew");
  expect(results.ready).toBe(true);
  expect(model.selection.get()?.source).toBe("history");
  files.setSource("README.md");
  await files.render("dewclip");
  expect(results.rows).toBe(history);
  await files.render("dewclip", true);
  expect(host.querySelector(".favorite-list .favorite-item-title")?.textContent).toBe(readme.title);
  expect(results.rows[0].favorite?.id).toBe(readme.id);
  expect(model.selection.get()?.source).toBe("history");
});

test("a failed refresh keeps the visible favorite and the next search retries even with the panel open", async () => {
  const files = documentLibrary();
  await files.render("dew", true);
  expect(model.selection.get()?.source).toBe("favorite");
  files.setSource("README.md/unavailable");
  await files.refresh();
  expect(results.ready).toBe(true);
  expect(host.querySelector(".favorite-list .favorite-item-title")?.textContent).toBe(readme.title);
  expect(model.selection.get()).toMatchObject({ source: "favorite", id: readme.id });
  files.setSource("README.zh-CN.md");
  await files.render("dewclip", true);
  expect(results.rows[0].favorite?.id).toBe(readme.id);
  await files.render("", true);
  expect(host.querySelector(".favorite-list .favorite-item-title")?.textContent).toBe(readme.title);
  await files.render("dewclip", true);
  expect(results.rows[0].favorite?.id).toBe(translated.id);
  expect(model.selection.get()).toMatchObject({ source: "favorite", id: translated.id });
});

function Panels() {
  const panels = useSidePanel();
  const favoritesRef = useRef<FavoritesPanelHandle>(null);
  const liveSearch = useLiveSearchController(0);
  const { search } = liveSearch;
  main = useFavoriteSearch({ ...options, search, history: [] }, panels);
  const { pushToast, openConfirm, closeConfirm, confirmDialog, toasts } = useOverlays(t);
  const requestRemoval = useItemRemoval(t, openConfirm, closeConfirm);
  const selection = useHistorySelection(main.rows, search, main.ready, false);
  preview = useEntryPreview({ items: main.rows, search, model: selection, favoritesRef, panels, enabled: true, sequentialActive: false });
  const { failed } = usePasteActions({
    t, pushToast, openConfirm, closeConfirm, hiddenAt: useRef(null),
    deleteAfterPaste: false, moveToTopAfterPaste: false, afterPaste: liveSearch.clear,
  });
  const pasteCallbacks = { afterPaste: liveSearch.clear, onPasteFailed: failed };
  actions = useFavoriteActions({ t, pushToast, requestRemoval, editItem: main.edit, ...pasteCallbacks });
  previewActions = usePreviewActions({ preview, panels, t, pushToast, ...pasteCallbacks });
  return <>
    <HistorySearchBox t={t} liveSearch={liveSearch} settled onClear={liveSearch.clear} />
    {main.matches?.top.map((item, index) => (
      <FavoriteSearchResult key={item.id} item={item} t={t} index={index} count={main.matches!.count}
        query={search} noHistory selected={index === 0} shortcutNumber={index + 1}
        onViewAll={main.viewAll} onMenu={actions.menuFor} onPaste={actions.pasteItem} />
    ))}
    <ConfirmDialog state={confirmDialog} confirmLabel={t("delete")} cancelLabel={t("cancel")} onClose={closeConfirm} />
    {panels.favoritesMounted && (
      <FavoritesPanel ref={favoritesRef} hidden={panels.panel.kind !== "favorites"} t={t}
        library={main.library} request={main.request} onPreviewChange={preview.fromFavorites ? preview.setFavorite : undefined}
        onPreviewMissing={preview.missing} requestRemoval={requestRemoval} {...pasteCallbacks} pushToast={pushToast} />
    )}
    {preview.entry && <PreviewPanel key={preview.entry.id} t={t} ref={preview.panelRef}
      entry={preview.entry} query={preview.query} onSelection={previewActions.onSelection} />}
    <output>{toasts.map(toast => toast.msg)}</output>
  </>;
}
const typeMain = (value: string) => act(() => {
  const input = host.querySelector<HTMLInputElement>(".searchbox-input")!;
  input.focus();
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const showPanels = () => {
  act(() => root.render(<Panels />));
  act(() => main.library.setItems(documents));
  typeMain(options.search);
};
const click = (selector: string) => act(() => host.querySelector<HTMLElement>(selector)!.click());

test.each([false, true])("failed favorite actions preserve the main search (copy only: %s)", async copyOnly => {
  showPanels();
  await act(async () => actions.pasteItem(translated, false, copyOnly));
  expect(host.querySelector<HTMLInputElement>(".searchbox-input")!.value).toBe(options.search);
  expect(host.querySelector("output")!.textContent).toContain(t(copyOnly ? "copy_only_failed" : "copy_failed"));
});

test("the shared favorite removal action requires confirmation and can be cancelled", () => {
  showPanels();
  act(() => actions.deleteItem(translated));
  expect(document.querySelector(".modal-message")?.textContent).toBe(t("confirm_delete_favorite"));
  act(() => document.querySelector<HTMLButtonElement>(".modal-actions button")!.click());
  expect(document.querySelector("[aria-modal]")).toBeNull();
  expect(main.library.items).toContain(translated);
});

test("view all clears the panel tag, carries the query, counts both tabs, and targets media for editing", () => {
  showPanels();
  expect(host.querySelectorAll(".search-favorite")).toHaveLength(3);
  expect(host.querySelector(".search-favorites-all")?.textContent).toBe("View all 4 in Favorites");
  expect(host.querySelector(".search-no-history")?.textContent).toBe("No matches in history");
  expect(host.querySelector(".search-favorite .favorite-card-tag mark")?.textContent).toBe("DewClip");
  expect(host.querySelector(".search-favorite .favorite-text")?.textContent).toBe(translated.content.split("\n", 2).join("\n"));
  click(".search-favorites-all");
  click('.favorite-tag-pill[title="DewClip"]');
  expect(host.querySelectorAll("[data-favorite-id]")).toHaveLength(1);
  click(".search-favorites-all");
  expect(host.querySelector(".favorite-tag-pill.is-active")?.textContent).toBe("All");
  click(".favorite-tabs button:last-child");
  click(".search-favorites-all");
  expect(host.querySelector<HTMLInputElement>(".favorite-search input")?.value).toBe("dewclip");
  expect(host.querySelector(".favorite-tabs .is-active")?.textContent).toBe("Phrases 3");
  expect(host.querySelector(".favorite-tabs button:last-child .favorite-tab-count")?.textContent?.trim()).toBe("1");
  expect(host.querySelectorAll("[data-favorite-id]")).toHaveLength(3);
  act(() => main.edit(plist));
  expect(document.activeElement?.closest("[data-favorite-id]")?.getAttribute("data-favorite-id")).toBe(String(plist.id));
  expect(host.querySelector(".favorite-editor-media-name")?.textContent).toBe(basename(plist.paths[0]));
});

test("typing in main search leaves the open panel alone until view all selects the matching media tab", () => {
  showPanels();
  click(".search-favorites-all");
  const files = ["FavoriteFields.tsx", "favoriteKeyboard.ts", "favoriteTags.ts", "favoriteList.ts"]
    .map(name => projectItem(`src/features/favorites/${name}`, "file"));
  act(() => main.library.setItems(files));
  typeMain("favorite");
  const panelSearch = host.querySelector<HTMLInputElement>(".favorite-search input")!;
  expect(panelSearch.value).toBe(options.search);
  expect(host.querySelector(".search-favorite .favorite-name mark")?.textContent).toBe("Favorite");
  click(".search-favorites-all");
  expect(panelSearch.value).toBe("favorite");
  expect(host.querySelector(".favorite-tabs .is-active")?.textContent).toBe("Images & Files 4");
});

test("a main-list favorite preview stays independent of an open panel and closes if its record disappears", () => {
  showPanels();
  click(".search-favorites-all");
  act(() => host.querySelector<HTMLInputElement>(".searchbox-input")!.focus());
  act(() => preview.toggle(false));
  expect(preview.entry?.favorite).toBe(translated);
  expect(preview.fromFavorites).toBe(false);
  act(() => main.library.setItems([changelog, readme]));
  expect(preview.entry).toBeNull();
  expect(preview.consumeReplacement()).toBe(true);
  expect(host.querySelector<HTMLElement>(".favorites-panel")?.style.display).not.toBe("none");
});

test("the same favorite uses the query from the panel that opened its preview", () => {
  showPanels();
  click(".search-favorites-all");
  typeMain("剪贴板");
  act(() => preview.toggle(false));
  const hit = () => host.querySelector(".preview-text mark[aria-current]")?.textContent?.toLowerCase();
  expect(hit()).toBe("剪贴板");
  act(() => preview.close());
  act(() => host.querySelector<HTMLElement>(`[data-favorite-id="${translated.id}"]`)!.focus());
  act(() => preview.toggle(false));
  expect(preview.fromFavorites).toBe(true);
  expect(preview.entry?.id).toBe(translated.id);
  expect(hit()).toBe(options.search);
  act(() => preview.handleFavoriteKey(new KeyboardEvent("keydown", { key: "ArrowDown" })));
  expect(preview.entry?.id).toBe(changelog.id);
  expect(hit()).toBe(options.search);
});

test("a failed selection paste keeps the same preview and restores it only after a native collapse", async () => {
  showPanels();
  act(() => preview.toggle(false));
  const panel = host.querySelector(".preview-panel");
  const range = document.createRange();
  range.selectNodeContents(host.querySelector(".preview-text mark")!);
  act(() => {
    window.getSelection()!.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
  });
  for (const collapsed of [false, true]) {
    await act(async () => {
      host.querySelector<HTMLButtonElement>(".preview-actions .is-primary")!.click();
      if (collapsed) expect(previewActions.deferCollapse()).toBe(true);
    });
    expect(previewActions.deferCollapse()).toBe(false);
    expect(previewActions.consumeRestore()).toBe(collapsed);
    expect(previewActions.consumeRestore()).toBe(false);
    expect(host.querySelector(".preview-panel")).toBe(panel);
    expect(host.querySelector<HTMLInputElement>(".searchbox-input")!.value).toBe(options.search);
    expect(host.querySelector("output")!.textContent).toContain(t("copy_failed"));
    expect(window.getSelection()!.toString()).toBe(range.toString());
  }
  act(() => window.getSelection()!.removeAllRanges());
});
