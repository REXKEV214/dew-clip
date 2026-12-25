// @vitest-environment happy-dom
import { readFileSync, statSync } from "node:fs";
import { act, lazy, Profiler, Suspense, useEffect, useRef, useState, useSyncExternalStore, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { installBrowserAcceleratorBlocker } from "../../shared/lib/blockBrowserAccelerators";
import type { ClipboardEntry, FavoriteItem, Locale, SidePanelKind } from "../../shared/types";
import ClipboardCard from "../clipboard/ClipboardCard";
import TypeTabs from "./TypeTabs";
import PreviewPanel from "../preview/PreviewPanel";
import AppHeader from "./AppHeader";
import { HistorySearchBox, type SearchBoxHandle } from "./SearchBox";
import HistoryFilters from "./HistoryFilters";
import { useHistoryFilters } from "./useHistoryFilters";
import { useKeyboard } from "./useKeyboard";
import { useSidePanel } from "./useSidePanel";
import { selectionIndex, selectionKey, useHistorySelection } from "./useHistorySelection";
import { cardActions } from "./useCardContextMenu";
import { createPanelShows, useSearchAfterPanelClose, useSearchOnShow } from "./panelShows";
import { useEntryPreview } from "../preview/useEntryPreview";
import type { FavoritesPanelHandle } from "../favorites/FavoritesPanel";
import { FavoriteSearchResult } from "../favorites/FavoriteSearchResult";
import { favoritePreview } from "../favorites/favoriteList";
import type { TypeFilter } from "../../shared/lib/clipboardTypes";
import { useLiveSearchController } from "../../shared/hooks/useLiveSearch";
import { useShortcutBadges } from "./useShortcutBadges";
import { useWindowClose } from "./useWindowClose";
import { useOverlays } from "./useOverlays";
import { ConfirmDialog } from "../../shared/components/Overlays";
import AppModal from "../../shared/components/AppModal";
import { useSpacePreview, type PreviewEntry } from "../preview/useSpacePreview";

const previewImage = `data:image/png;base64,${readFileSync("src/assets/logo.png").toString("base64")}`;
const items: ClipboardEntry[] = [
  { id: 1, content_type: "text", content: "First", source_app: "Notes", timestamp: 1, preview: "", is_pinned: false },
  { id: 2, content_type: "text", content: "Second", source_app: "Notes", timestamp: 2, preview: "", is_pinned: false },
];
const saved: FavoriteItem = {
  ...items[0], created_at: 45, title: items[0].source_app, tags: [], paths: [], sort_order: 0,
};
const targetName = (entry: PreviewEntry) => entry.favorite ? `favorite ${entry.id}` : String(entry.id);
const noAction = () => {};
let host: HTMLDivElement;
let root: Root;
let uninstall: () => void;
let used: string[];
let commits: string[];
let shows: ReturnType<typeof createPanelShows>;

function SelectionOutput({ model, text, badges, renders, rows, t }: {
  model: ReturnType<typeof useHistorySelection>; text: string; badges: boolean; renders: number;
  rows: PreviewEntry[]; t: (key: string) => string;
}) {
  const selection = useSyncExternalStore(model.selection.subscribe, model.selection.get);
  const selected = model.getSelectedIndex();
  return <>
    <output data-badges={badges} data-selected={selected ?? undefined} data-explicit={selection?.explicit} data-renders={renders}>{text}</output>
    {rows.map((item, index) => item.favorite ? <FavoriteSearchResult
      key={`favorite:${item.id}:${item.created_at}`} item={item.favorite} t={t} query={text} selected={selected === index}
      index={index} count={rows.filter(row => row.favorite).length} noHistory={false} shortcutNumber={badges ? index + 1 : undefined}
      onViewAll={noAction} onPaste={favorite => used.push(`paste favorite ${favorite.id}`)}
      onMenu={favorite => used.push(`menu favorite ${favorite.id}`)} />
      : <ClipboardCard key={`${item.id}:${item.created_at}`} item={item} t={t}
      shortcutNumber={badges && index < 9 ? index + 1 : undefined}
      selected={selected === index} batchMode={false} batchChecked={false} onPaste={noAction}
      onToggleBatch={noAction} onContextMenu={noAction} onEdit={noAction} onTogglePin={noAction} onDelete={noAction}
      onPasteAsText={noAction} searchTerm={text} />)}
  </>;
}

const Harness = ({
  ready = true, blocked = false, batch = false, settled = true, language = "en", rows = items,
  unsaved = false, closingBlocked = false, dialogOpen = false, panel = null, profile = false, undoDelete,
}: {
  ready?: boolean; profile?: boolean; blocked?: boolean; batch?: boolean; settled?: boolean; language?: Locale; rows?: PreviewEntry[];
  unsaved?: boolean; closingBlocked?: boolean; dialogOpen?: boolean; panel?: SidePanelKind | null;
  undoDelete?: () => void;
}) => {
  const t = (key: string) => translations[language][key as TranslationKey];
  const { confirmDialog, closeConfirm, openConfirm } = useOverlays(t);
  const search = useLiveSearchController(150);
  const filters = useHistoryFilters();
  const renders = useRef(0);
  renders.current += 1;
  const field = useRef<SearchBoxHandle>(null);
  const pending = search.getDraft().trim() !== search.search || !settled;
  const badges = useShortcutBadges(!batch && !blocked);
  const [typeFilter, setTypeFilter] = useState<TypeFilter | null>(null);
  const query = JSON.stringify([typeFilter, search.search, filters.filter]);
  const model = useHistorySelection(rows, query, settled, batch);
  const panels = useSidePanel();
  const favoritesRef = useRef<FavoritesPanelHandle>(null);
  const preview = useEntryPreview({
    items: rows, search: search.search, model, panels, favoritesRef, enabled: !blocked && !batch && !pending, sequentialActive: false,
  });
  useSearchAfterPanelClose(field, panels.panel.kind ?? panel, blocked);
  const focusOnShow = useSearchOnShow(field, ready, blocked, model.resetSelection, preview.close);
  useEffect(() => {
    shows = createPanelShows(noAction, noAction, focusOnShow);
    shows.visibilityChanged(true);
    return () => shows.dispose();
  }, [focusOnShow]);
  const windowClose = useWindowClose({
    t, openConfirm, closeConfirm,
    blocked: () => closingBlocked,
    hasUnsavedChanges: () => unsaved,
    hideWindow: async () => {
      preview.reset();
      used.push("window hidden");
    },
  });
  useKeyboard({
    items: rows,
    enabled: !batch && !blocked,
    get selectedIndex() { return model.getSelectedIndex(); },
    get explicitSelection() { return model.selection.get()?.explicit; },
    setSelectedIndex: preview.select,
    preview, typeFilter, setTypeFilter,
    paste: (entry) => used.push(`paste ${targetName(entry)}`),
    pastePlain: (entry) => used.push(`plain ${targetName(entry)}`),
    copy: (entry) => used.push(`copy ${targetName(entry)}`),
    remove: entry => {
      model.markKeyboardRemoval(entry);
      used.push(`remove ${entry.id}`);
    },
    edit: entry => used.push(`edit ${targetName(entry)}`),
    menu: entry => used.push(`menu ${targetName(entry)}`),
    openFavorites: () => used.push("favorites opened"),
    undoDelete,
    filters,
    focusSearch: selection => field.current?.focus(selection),
    openSettings: () => used.push("settings opened"),
    searchPending: () => search.getDraft().trim() !== search.search || !settled,
    flushSearch: () => search.flush(search.getDraft()),
    isSearchComposing: search.isComposing,
    ...windowClose,
    dismiss: () => {
      if (panels.requestedKind.current === "preview") preview.close();
      else search.clear();
      return true;
    },
    panel: batch ? "batch" : panels.panel.kind ?? panel,
    blocked,
    batchCount: 0,
    canSelectAll: settled,
    startBatchSelectAll: () => used.push("batch"),
    toggleSelectAll: noAction,
    requestBatchDelete: noAction,
  });
  return (
    <>
      <Profiler id="header" onRender={(id) => commits.push(id)}><AppHeader t={t} showSettings={false} isWindowPinned={false} pinMode="normal"
        favoritesOpen={false} sequentialActive={false} sequentialCount={0} sequentialHotkey=""
        onBack={noAction} onToggleFavorites={noAction} onToggleSequential={noAction} onTogglePinned={noAction}
        onSelectPinMode={noAction} onCloseWindow={windowClose.requestCloseWindow} onClearHistory={noAction}
        onOpenSettings={noAction} /></Profiler>
      <HistoryFilters filters={filters} t={t} locale={language}>
        <Profiler id="search" onRender={(id) => commits.push(id)}><HistorySearchBox
          ref={field}
          t={t}
          liveSearch={search}
          onClear={search.clear}
        /></Profiler>
      </HistoryFilters>
      {profile && <>
        <Profiler id="tabs" onRender={(id) => commits.push(id)}><TypeTabs t={t} value={null} onChange={noAction} /></Profiler>
        <Profiler id="preview" onRender={(id) => commits.push(id)}>
          <PreviewPanel t={t} entry={{ ...items[0]!, content_type: "image", content: previewImage }} onSelection={console.error} />
        </Profiler>
      </>}
      <SelectionOutput model={model} text={search.search} badges={badges} renders={renders.current} rows={rows} t={t} />
      {panels.panel.kind === "preview" && preview.entry?.favorite && (
        <PreviewPanel key={preview.entry.id} ref={preview.panelRef} entry={preview.entry} t={t}
          query={preview.query} onSelection={(action, text) => used.push(`${action} selection ${text}`)} />
      )}
      <p data-preview={panels.panel.kind === "preview" && preview.entry ? targetName(preview.entry) : undefined}
        data-highlight={preview.query}>{preview.entry?.content ?? "Preview text"}</p>
      <textarea aria-label="Editor" />
      <AppModal open={dialogOpen} onClose={noAction} ariaLabel="Open dialog"><button>Close</button></AppModal>
      <ConfirmDialog state={confirmDialog} confirmLabel={confirmDialog.confirmLabel ?? t("confirm")}
        cancelLabel={t("cancel")} onClose={closeConfirm} />
    </>
  );
};

const mount = (options: ComponentProps<typeof Harness> = {}) => {
  const firstFrame = !host.hasChildNodes();
  act(() => root.render(<Harness {...options} />));
  if (firstFrame) advance(16);
};
const input = () => host.querySelector("input")!;
const applied = () => host.querySelector("output")!.textContent;
const previewed = () => host.querySelector("p")?.dataset.preview;
const picked = () => host.querySelector(".card.is-selected")?.id;
const badges = () => host.querySelector("output")!.dataset.badges === "true";
const advance = (ms: number) => act(() => vi.advanceTimersByTime(ms));
const edit = (value: string) => act(() => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), value);
  input().dispatchEvent(new Event("input", { bubbles: true }));
});
const key = (name: string, options: KeyboardEventInit = {}, target: EventTarget = window, type = "keydown") => {
  const event = new KeyboardEvent(type, { key: name, bubbles: true, cancelable: true, ...options });
  act(() => { target.dispatchEvent(event); });
  return event;
};

const mouse = (target: Element, screenX: number, screenY: number, type = "mousemove") => {
  act(() => target.dispatchEvent(new MouseEvent(type, { bubbles: true, screenX, screenY })));
};

const tapSpace = () => {
  key(" ", { code: "Space" });
  key(" ", { code: "Space" }, window, "keyup");
};

// happy-dom 按文档里是否还有可获得焦点的元素判断 hasFocus。
function withoutWindowFocus(run: () => void) {
  const html = document.documentElement;
  html.remove();
  try {
    expect(document.hasFocus()).toBe(false);
    run();
  } finally {
    document.append(html);
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  used = [];
  commits = [];
  // main.tsx installs the blocker before React mounts the app's listener.
  uninstall = installBrowserAcceleratorBlocker({ allowDevReload: false });
  root = createRoot(host);
});

test("Enter on a focused toolbar button keeps the selected clipboard item intact", () => {
  mount();
  key("ArrowDown");
  const settings = host.querySelector<HTMLButtonElement>(".settings-button")!;
  act(() => settings.focus());
  expect(key("Enter", {}, settings).defaultPrevented).toBe(false);
  expect(used).toEqual([]);
  key("Enter", {}, input());
  expect(used).toEqual(["paste 2"]);
});

test.each([true, false])("browser shortcuts reach the recorder with developer shortcuts enabled or disabled (%s)", allowDevReload => {
  uninstall();
  uninstall = installBrowserAcceleratorBlocker({ allowDevReload });
  const recorder = document.createElement("div");
  recorder.dataset.hotkeyRecording = "true";
  host.append(recorder);
  const received: string[] = [];
  recorder.addEventListener("keydown", event => received.push(event.key));
  for (const name of ["C", "r", "f", "0"]) {
    expect(key(name, { metaKey: true, shiftKey: name === "C" }, recorder).defaultPrevented).toBe(true);
  }
  expect(received).toEqual(["C", "r", "f", "0"]);
});

const toggleFilters = () => key("ƒ", { metaKey: true, altKey: true, code: "KeyF" }, document.activeElement!);

test("Tab and Shift+Tab change categories without moving focus or changing the search", () => {
  mount();
  edit("Notes");
  advance(160);
  act(() => input().focus());
  for (const shiftKey of [false, true]) {
    key("ArrowDown", {}, input());
    expect(picked()).toBe("clipboard-item-2");
    expect(key("Tab", { shiftKey }, input()).defaultPrevented).toBe(true);
    expect(picked()).toBe("clipboard-item-1");
    expect(document.activeElement).toBe(input());
    expect(input().value).toBe("Notes");
  }
});

test("closing filters by shortcut or Escape restores search focus and preserves the text", () => {
  mount();
  edit("Notes");
  advance(160);
  act(() => input().focus());
  toggleFilters();
  expect(document.querySelector(".history-filter-panel")).not.toBeNull();
  toggleFilters();
  expect(document.querySelector(".history-filter-panel")).toBeNull();
  expect(document.activeElement).toBe(input());
  expect(input().value).toBe("Notes");
  const trigger = host.querySelector<HTMLButtonElement>(".history-filter-trigger")!;
  act(() => { trigger.focus(); trigger.click(); });
  const field = document.querySelector<HTMLInputElement>('[role="combobox"]')!;
  expect(field).not.toBeNull();
  key("Escape", {}, field);
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(document.activeElement).toBe(input());
  expect(input().value).toBe("Notes");
});

test("switching dates waits for current results and updates preview without changing its highlight words", () => {
  mount();
  edit("Notes");
  advance(160);
  key("ArrowDown", {}, input());
  key("y", { metaKey: true }, input());
  expect(previewed()).toBe("2");
  for (const preset of [0, 1]) {
    toggleFilters();
    mount({ settled: false });
    act(() => document.querySelectorAll<HTMLButtonElement>(".history-date-presets button")[preset].click());
    expect(picked()).toBeUndefined();
    toggleFilters();
    mount();
    expect(picked()).toBe("clipboard-item-1");
    expect(previewed()).toBe("1");
    expect(host.querySelector("p")!.dataset.highlight).toBe("Notes");
    key("ArrowDown", {}, input());
    expect(previewed()).toBe("2");
  }
});

test.each(["favorites", "queue"] as const)("Tab and Space stay available on %s panel controls", (kind) => {
  mount({ panel: kind });
  const panel = document.createElement("aside");
  panel.className = "side-panel";
  host.append(panel);
  for (const tag of ["button", "a", "div", "span", "video"]) {
    const control = document.createElement(tag);
    if (tag === "a") control.setAttribute("href", "#");
    if (tag === "video") control.setAttribute("controls", "");
    if (tag === "div") control.setAttribute("role", "button");
    if (tag === "span") control.setAttribute("role", "tab");
    panel.append(control);
    expect(key("Tab", {}, control).defaultPrevented).toBe(false);
    expect(key("Tab", { shiftKey: true }, control).defaultPrevented).toBe(false);
    expect(key(" ", { code: "Space" }, control).defaultPrevented).toBe(false);
  }
  expect(key("Tab", {}, input()).defaultPrevented).toBe(true);
});

afterEach(() => {
  act(() => root.unmount());
  uninstall();
  host.remove();
  window.getSelection()?.removeAllRanges();
  vi.useRealTimers();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

test("arrow navigation only commits the selected list", () => {
  mount({ profile: true });
  commits.length = 0;
  key("ArrowDown");
  key("ArrowDown");
  key("ArrowUp");
  expect(commits).toEqual([]);
});

test("history and favorites sharing both id and creation time have separate selections", () => {
  const history = { ...items[0], created_at: 45 };
  const favorite = favoritePreview(saved);
  const rows = [{ ...history, created_at: 46 }, favorite, history];
  expect(selectionIndex(rows, selectionKey(history))).toBe(2);
  expect(selectionIndex(rows, selectionKey(favorite))).toBe(1);
});

test("card menu actions match the card type, translation availability and pin state", () => {
  const operated: ClipboardEntry[] = [];
  const record = (entry: ClipboardEntry) => { operated.push(entry); };
  const options = {
    t: (name: string) => translations.zh[name as TranslationKey],
    edit: record, translate: record, togglePin: record, remove: record,
  };
  const actions = cardActions(items[0], options);
  expect(actions.map(action => action.text)).toEqual(["编辑", "翻译", "置顶", "删除"]);
  actions.forEach(action => action.action!());
  expect(operated).toEqual(Array(4).fill(items[0]));
  const pinned = { ...items[1], is_pinned: true, content_type: "image" };
  const image = cardActions(pinned, options);
  expect(image.map(action => action.text)).toEqual(["取消置顶", "删除"]);
  expect(image[1].modalAction!()).toBe(true);
  expect(operated[operated.length - 1]).toBe(pinned);
  expect(cardActions(items[0], { ...options, translate: undefined }).map(action => action.text))
    .toEqual(["编辑", "置顶", "删除"]);
});

describe("the WebView keyboard listeners", () => {
  test("favorite actions, shortcuts and hover previews follow the visible order across identical records", () => {
    const history = { ...items[0], created_at: saved.created_at };
    mount({ rows: [favoritePreview(saved), history, items[1]], panel: "favorites" });
    const favorite = host.querySelector<HTMLElement>(".search-favorite")!;
    act(() => input().focus());
    key("Meta", { metaKey: true }, input());
    advance(310);
    expect([...host.querySelectorAll("kbd.card-shortcut")].map(node => node.textContent)).toEqual(["⌘1", "⌘2", "⌘3"]);
    key("Enter", {}, input());
    key("Enter", { shiftKey: true }, input());
    for (const name of ["c", "k", "e", "2", "1"]) key(name, { metaKey: true }, input());
    act(() => favorite.click());
    const menu = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    act(() => favorite.dispatchEvent(menu));
    expect(menu.defaultPrevented).toBe(true);
    expect(used).toEqual(["paste favorite 1", "plain favorite 1", "copy favorite 1", "menu favorite 1", "edit favorite 1",
      "paste 1", "paste favorite 1", "paste favorite 1", "menu favorite 1"]);
    key("ArrowDown");
    mouse(favorite, 12, 14);
    tapSpace();
    expect(previewed()).toBe("favorite 1");
    key("ArrowDown");
    expect(previewed()).toBe("1");
    key("ArrowUp");
    expect(previewed()).toBe("favorite 1");
  });

  test("a favorite in the main results never deletes history, even when both identities match", () => {
    const history = { ...items[0], created_at: saved.created_at };
    const favorite = favoritePreview(saved);
    mount({ rows: [favorite, history] });
    key("y", { metaKey: true });
    expect(previewed()).toBe("favorite 1");
    key("Backspace", { metaKey: true });
    key("Delete");
    expect(used).toEqual([]);
    key("ArrowDown");
    key("Backspace", { metaKey: true });
    expect(used).toEqual(["remove 1"]);
  });

  test("removing a previewed favorite never forwards Return to an identical history record", () => {
    const history = { ...items[0], created_at: saved.created_at };
    mount({ rows: [favoritePreview(saved), history] });
    key("y", { metaKey: true });
    mount({ rows: [history] });
    expect(previewed()).toBeUndefined();
    key("Enter");
    expect(used).toEqual([]);
  });

  test("invoking the pinned hotkey during preview cannot leave the previous card as a target", () => {
    mount();
    key("ArrowDown");
    key("y", { metaKey: true });
    expect(previewed()).toBe("2");
    act(() => shows.searchRequested());
    expect(picked()).toBe("clipboard-item-1");
    expect(previewed()).toBeUndefined();
    key("Backspace", { metaKey: true }, input());
    key("Enter", {}, input());
    expect(used).toEqual(["paste 1"]);
  });

  test("a new query moves the open preview to the new default without pasting on submit", () => {
    mount();
    key("ArrowDown");
    key("y", { metaKey: true });
    edit("notes");
    key("Enter", {}, input());
    expect(previewed()).toBe("1");
    expect(picked()).toBe("clipboard-item-1");
    expect(used).toEqual([]);
  });

  test("the preview waits for a new search, then follows its first result or closes on no results", () => {
    mount();
    key("y", { metaKey: true });
    mount({ settled: false });
    edit("second");
    advance(150);
    key("Enter", {}, input());
    expect(used).toEqual([]);
    mount({ rows: [items[1]] });
    expect(previewed()).toBe("2");
    edit("absent");
    mount({ settled: false, rows: [] });
    advance(150);
    mount({ rows: [] });
    expect(previewed()).toBeUndefined();
  });

  test("returning to the previous query before results arrive keeps the preview on the new default", () => {
    mount();
    key("ArrowDown");
    key("y", { metaKey: true });
    mount({ settled: false });
    edit("notes");
    advance(150);
    edit("");
    advance(150);
    mount();
    expect(previewed()).toBe("1");
  });

  test("preview navigation respects composition and routes only command shortcuts to the selected text", () => {
    const rows = ["README.zh-CN.md", "README.md"].map(path => {
      const file = statSync(path);
      const content = readFileSync(path, "utf8");
      return favoritePreview({
        id: file.ino, created_at: file.birthtimeMs, content, preview: content.slice(0, 160), content_type: "text",
        source_app: "Git", paths: [], title: path, tags: [], sort_order: 0,
      });
    });
    mount({ rows });
    edit("dewclip");
    advance(150);
    key("y", { metaKey: true });
    const active = () => host.querySelector(".preview-text mark[aria-current]");
    const marks = host.querySelectorAll(".preview-text mark");
    expect(active()).toBe(marks[0]);
    const range = document.createRange();
    range.setStartBefore(marks[0]);
    range.setEndAfter(marks[1]);
    const text = range.toString();
    expect(text).toContain("\n");
    act(() => {
      window.getSelection()!.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    });
    expect(host.querySelectorAll(".preview-actions button")).toHaveLength(2);
    for (const name of ["g", "Enter"]) key(name, { metaKey: true, isComposing: true }, input());
    act(() => input().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })));
    for (const name of ["g", "Enter"]) key(name, { metaKey: true }, input());
    act(() => input().dispatchEvent(new CompositionEvent("compositionend", { bubbles: true })));
    expect(active()).toBe(marks[0]);
    expect(used).toEqual([]);
    key("g", { metaKey: true });
    expect(active()).toBe(marks[1]);
    key("G", { shiftKey: true, metaKey: true });
    key("G", { shiftKey: true, metaKey: true });
    expect(active()).toBe(marks[marks.length - 1]);
    key("g", { metaKey: true });
    expect(active()).toBe(marks[0]);
    expect(key("c", { metaKey: true }).defaultPrevented).toBe(true);
    expect(key("Enter", { metaKey: true }).defaultPrevented).toBe(true);
    key("Enter", { metaKey: true, repeat: true });
    key("Enter");
    expect(used).toEqual([`copy selection ${text}`, `paste selection ${text}`, `paste favorite ${rows[0].id}`]);
    key("ArrowDown");
    expect(previewed()).toBe(`favorite ${rows[1].id}`);
    expect(host.querySelector(".preview-actions")).toBeNull();
    expect(active()).toBe(host.querySelector(".preview-text mark"));
    key("Escape");
    expect(host.querySelector(".preview-panel")).toBeNull();
  });

  test("holding Return cannot paste the replacement after the previous item vanishes", () => {
    mount();
    key("Enter");
    mount({ rows: [items[1]] });
    key("Enter", { repeat: true });
    expect(used).toEqual(["paste 1"]);
    key("Enter");
    expect(used).toEqual(["paste 1", "paste 2"]);
  });

  test("a refresh that replaces the selected id cannot take Return before the new selection is visible", () => {
    mount();
    mount({ rows: [{ ...items[0], created_at: 50 }, items[1]] });
    key("Enter");
    expect(used).toEqual([]);
    advance(32);
    key("Enter");
    expect(used).toEqual(["paste 1"]);
  });

  test("initial search focus waits for settings", () => {
    mount({ ready: false });
    expect(document.activeElement).not.toBe(input());
    mount();
    expect(document.activeElement).toBe(input());
  });

  test("a dialog shown on startup keeps focus when settings finish loading", () => {
    mount({ ready: false });
    mount({ dialogOpen: true });
    expect(document.activeElement).not.toBe(input());
    advance(32);
    expect(document.activeElement?.closest('[aria-modal="true"]')).not.toBeNull();
  });

  test("show and the pinned hotkey select the query but ordinary focus changes do not", () => {
    mount();
    edit("搜索");
    advance(150);
    shows.hidden();
    act(() => input().blur());
    expect(document.activeElement).not.toBe(input());
    shows.shown();
    advance(32);
    expect(document.activeElement).toBe(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([0, 2]);
    key("ArrowDown", {}, input());
    expect(picked()).toBe("clipboard-item-2");
    const editor = host.querySelector("textarea")!;
    act(() => editor.focus());
    act(() => {
      window.dispatchEvent(new Event("blur"));
      window.dispatchEvent(new Event("focus"));
    });
    mount({ rows: [...items] });
    expect(document.activeElement).toBe(editor);
    expect(picked()).toBe("clipboard-item-2");
    act(() => shows.searchRequested());
    expect(document.activeElement).toBe(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([0, 2]);
    expect(picked()).toBe("clipboard-item-1");
    act(() => editor.focus());
    mount({ blocked: true });
    act(() => shows.searchRequested());
    expect(document.activeElement).toBe(editor);
    mount({ dialogOpen: true });
    advance(32);
    const button = document.activeElement;
    act(() => shows.searchRequested());
    expect(document.activeElement).toBe(button);
  });

  test.each(["shown", "searchRequested"] as const)("%s waits for a late focus event only while still shown", request => {
    mount();
    edit("发票");
    advance(150);
    act(() => input().blur());
    if (request === "shown") shows.hidden();
    withoutWindowFocus(() => {
      act(() => shows[request]());
      advance(32);
    });
    expect(document.activeElement).not.toBe(input());
    act(() => window.dispatchEvent(new Event("focus")));
    expect(document.activeElement).toBe(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([0, 2]);

    act(() => input().blur());
    act(() => window.dispatchEvent(new Event("focus")));
    expect(document.activeElement).not.toBe(input());
    shows.hidden();
    shows.shown();
    withoutWindowFocus(() => {
      advance(32);
      if (request === "searchRequested") act(() => shows.searchRequested());
      shows.hidden();
    });
    act(() => window.dispatchEvent(new Event("focus")));
    expect(document.activeElement).not.toBe(input());
  });

  test.each(["edit", "translate", "favorites", "preview", "batch", "queue"] as const)(
    "closing %s restores the main search without selecting its text", panel => {
      mount({ panel });
      edit("发票");
      act(() => input().select());
      act(() => host.querySelector("button")!.focus());
      mount();
      expect(document.activeElement).toBe(input());
      expect([input().selectionStart, input().selectionEnd]).toEqual([2, 2]);
    }
  );

  test("closing a panel respects other fields, dialogs and a window that lost focus", () => {
    mount({ panel: "preview" });
    const editor = host.querySelector("textarea")!;
    act(() => editor.focus());
    mount();
    expect(document.activeElement).toBe(editor);
    mount({ panel: "queue", dialogOpen: true });
    advance(32);
    const button = document.activeElement;
    mount({ dialogOpen: true });
    expect(document.activeElement).toBe(button);
    mount({ panel: "batch" });
    act(() => host.querySelector("button")!.focus());
    withoutWindowFocus(() => mount());
    act(() => window.dispatchEvent(new Event("focus")));
    expect(document.activeElement).not.toBe(input());
  });

  test("typing from outside search appends to the existing term and Escape leaves the caret in search", () => {
    mount();
    edit("发票");
    act(() => input().select());
    act(() => input().blur());
    expect(key("2").defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([2, 2]);
    key("Escape", {}, input());
    expect(input().value).toBe("");
    expect(document.activeElement).toBe(input());
  });

  test("typing on the list leaves the printable event available to the focused search", () => {
    mount();
    act(() => input().blur());
    expect(key("a").defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(input());
    edit("a");
    expect(key(" ", { code: "Space" }, input()).defaultPrevented).toBe(false);
    expect(key("Backspace", { metaKey: true }, input()).defaultPrevented).toBe(false);
    expect(key("a", { metaKey: true }, input()).defaultPrevented).toBe(false);
    expect(used).toEqual([]);
  });

  test("Space uses the highlighted card after showing or navigating until screen coordinates change", () => {
    mount();
    const first = host.querySelector("#clipboard-item-1")!;
    const second = host.querySelector("#clipboard-item-2")!;
    mouse(first, 40, 50);
    mouse(second, 40, 130);
    shows.hidden();
    shows.shown();
    advance(32);
    mouse(second, 40, 130, "mouseover");
    tapSpace();
    expect(previewed()).toBe("1");
    tapSpace();
    mouse(first, 40, 50);
    key("ArrowDown");
    mouse(first, 40, 50, "mouseover");
    mouse(first, 40, 50);
    tapSpace();
    expect(previewed()).toBe("2");
    tapSpace();
    mouse(first, 41, 50);
    tapSpace();
    expect(previewed()).toBe("1");
    expect(picked()).toBe("clipboard-item-1");
  });

  test.each(["search", "type", "pinned shortcut"])("Space disregards the stationary pointer after changing %s", change => {
    mount();
    const second = host.querySelector("#clipboard-item-2")!;
    mouse(second, 28, 129);
    mouse(second, 28, 130);
    if (change === "search") {
      edit("notes");
      advance(150);
    } else if (change === "type") key("Tab");
    else act(() => shows.searchRequested());
    mouse(second, 28, 130, "mouseover");
    mouse(second, 28, 130);
    tapSpace();
    expect(previewed()).toBe("1");
  });

  test("Space on the hovered card makes Return, Copy, Edit, Menu and Delete all target that card", () => {
    mount();
    act(() => input().focus());
    const other = host.querySelector("#clipboard-item-2 .card-text")!;
    mouse(other, 50, 125, "mouseover");
    mouse(other, 50, 125);
    key(" ", { code: "Space" }, input());
    key(" ", { code: "Space" }, input(), "keyup");
    expect(previewed()).toBe("2");
    expect(picked()).toBe("clipboard-item-2");
    key("Enter", {}, input());
    for (const name of ["c", "e", "k", "Backspace"]) key(name, { metaKey: true }, input());
    expect(used).toEqual(["paste 2", "copy 2", "edit 2", "menu 2", "remove 2"]);
  });

  test("Command+Y works with search text, arrows move the preview, and refresh keeps the same identity", () => {
    mount();
    edit("notes");
    advance(150);
    key("y", { metaKey: true }, input());
    expect(previewed()).toBe("1");
    key("ArrowDown", {}, input());
    expect(previewed()).toBe("2");
    mount({ rows: [{ ...items[1], content: "Updated" }, items[0]] });
    expect(host.querySelector("p")?.textContent).toBe("Updated");
    expect(picked()).toBe("clipboard-item-2");
    key("Enter", {}, input());
    key("ArrowDown", {}, input());
    expect(previewed()).toBe("1");
    key("ArrowUp", {}, input());
    expect(previewed()).toBe("2");
    key("y", { metaKey: true }, input());
    expect(previewed()).toBeUndefined();
    key("Enter", {}, input());
    expect(used).toEqual(["paste 2", "paste 2"]);
  });

  test.each(["Enter", "c", "Backspace", "ArrowDown"])("a vanished preview closes without forwarding %s", name => {
    mount();
    key("ArrowDown");
    key("y", { metaKey: true });
    expect(previewed()).toBe("2");
    mount({ rows: [items[0], { ...items[1], created_at: 123 }] });
    expect(previewed()).toBeUndefined();
    expect(key(name, { metaKey: name === "c" || name === "Backspace" }).defaultPrevented).toBe(true);
    expect(used).toEqual([]);
    expect(picked()).toBe("clipboard-item-1");
    key("Enter");
    expect(used).toEqual(["paste 1"]);
  });

  test("switching windows cancels both the pending tap and a held preview", () => {
    mount();
    for (const delay of [120, 300]) {
      key(" ", { code: "Space" });
      advance(delay);
      expect(previewed()).toBe(delay < 250 ? undefined : "1");
      act(() => window.dispatchEvent(new Event("blur")));
      advance(300);
      key(" ", { code: "Space" }, window, "keyup");
      expect(previewed()).toBeUndefined();
    }
  });

  test("separate Command+Backspace presses remove neighbors, repeats and default selection are safe", () => {
    const remove = (repeat = false) => key("Backspace", { metaKey: true, repeat }, input());
    const last = { ...items[1], id: 3, created_at: 3 };
    const newCopy = { ...items[0], id: 4, created_at: 4 };
    mount({ rows: [...items, last] });
    act(() => shows.searchRequested());
    remove();
    expect(used).toEqual([]);
    key("ArrowDown", {}, input());
    key("y", { metaKey: true }, input());
    remove();
    mount({ rows: [newCopy, items[0], last] });
    expect(previewed()).toBeUndefined();
    expect(picked()).toBe("clipboard-item-3");
    remove(true);
    expect(used).toEqual(["remove 2"]);
    remove();
    mount({ rows: [newCopy, items[0]] });
    expect(picked()).toBe("clipboard-item-1");
    expect(host.querySelector("output")!.dataset.explicit).toBe("true");
    expect(used).toEqual(["remove 2", "remove 3"]);
  });

  test("restoring a row above a keyboard deletion's neighbor keeps its preview and paste target", () => {
    mount();
    key("ArrowUp", {}, input());
    key("Backspace", { metaKey: true }, input());
    mount({ rows: [items[1]] });
    key("y", { metaKey: true }, input());
    expect(previewed()).toBe("2");
    mount();
    expect(picked()).toBe("clipboard-item-2");
    expect(previewed()).toBe("2");
    key("Enter", {}, input());
    expect(used).toEqual(["remove 1", "paste 2"]);
  });

  test("batch has no selection, changing tabs resets it and Command+Z uses only a supplied callback", () => {
    mount();
    key("z", { metaKey: true }, input());
    expect(used).toEqual([]);
    mount({ undoDelete: () => used.push("undo") });
    key("z", { metaKey: true }, input());
    key("f", { metaKey: true, shiftKey: true }, input());
    key("ArrowDown", {}, input());
    key("Tab", {}, input());
    expect(picked()).toBe("clipboard-item-1");
    key("a", { metaKey: true }, input());
    mount({ batch: true });
    expect(picked()).toBeUndefined();
    key("Enter");
    expect(used).toEqual(["undo", "favorites opened", "batch"]);
    mount();
    expect(picked()).toBe("clipboard-item-1");
  });

  test("a copy arriving just before Return keeps the already highlighted result", () => {
    mount({ rows: [items[0]] });
    expect(host.querySelector("output")!.dataset.selected).toBe("0");
    mount({ rows: [items[1], items[0]] });
    expect(host.querySelector("output")!.dataset.selected).toBe("1");
    key("Enter", {}, input());
    expect(used).toEqual(["paste 1"]);
  });

  test("empty search accepts Space but composition keeps Space, arrows, Escape and Return", () => {
    mount({ language: "zh" });
    act(() => {
      input().focus();
      input().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    });
    for (const name of [" ", "ArrowDown", "ArrowUp", "Escape", "Enter"]) {
      expect(key(name, name === " " ? { code: "Space" } : {}, input()).defaultPrevented).toBe(false);
    }
    advance(300);
    expect(document.activeElement).toBe(input());
    expect(used).toEqual([]);
    act(() => input().dispatchEvent(new CompositionEvent("compositionend", { bubbles: true })));
    expect(key(" ", { code: "Space" }, input()).defaultPrevented).toBe(true);
    key(" ", { code: "Space" }, input(), "keyup");
    expect(previewed()).toBe("1");
  });

  test("Command+comma opens Settings and leaves composition and open dialogs alone", () => {
    mount();
    key(",", { metaKey: true, isComposing: true });
    expect(used).toEqual([]);
    expect(key(",", { metaKey: true }).defaultPrevented).toBe(true);
    mount({ dialogOpen: true });
    key(",", { metaKey: true });
    expect(used).toEqual(["settings opened"]);
  });

  test("Command+F focuses and selects the search term while WebView accelerators stay blocked", () => {
    mount();
    edit("existing");
    act(() => input().blur());
    for (const name of ["r", "g", "F3"]) {
      expect(key(name, { metaKey: name !== "F3" }).defaultPrevented).toBe(true);
      expect(document.activeElement).not.toBe(input());
    }
    for (const mods of [{ altKey: true }, { isComposing: true }]) {
      expect(key("f", { metaKey: true, ...mods }).defaultPrevented).toBe(false);
      expect(document.activeElement).not.toBe(input());
    }
    expect(key("f", { metaKey: true }).defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([0, 8]);
    act(() => input().blur());
    mount({ batch: true });
    expect(key("f", { ctrlKey: true }).defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(input());
  });

  test("settings and an open dialog keep focus while the native Find bar stays blocked", () => {
    mount({ blocked: true });
    expect(key("f", { metaKey: true }).defaultPrevented).toBe(true);
    expect(document.activeElement).not.toBe(input());
    mount();
    const dialog = document.createElement("div");
    dialog.setAttribute("aria-modal", "true");
    host.append(dialog);
    expect(key("f", { metaKey: true }).defaultPrevented).toBe(true);
    expect(document.activeElement).not.toBe(input());
  });

  test("Command+W reaches the close entry through the capture listeners and ignores repeat", () => {
    mount({ blocked: true });
    act(() => input().focus());
    expect(key("W", { metaKey: true, repeat: true }, input()).defaultPrevented).toBe(true);
    expect(used).toEqual([]);
    expect(key("W", { metaKey: true }, input()).defaultPrevented).toBe(true);
    expect(used).toEqual(["window hidden"]);
    expect(document.activeElement).not.toBe(input());
  });

  test("Command+W leaves composing in the search or another editor and hotkey recording alone", () => {
    mount();
    for (const field of [input(), host.querySelector("textarea")!]) {
      act(() => {
        field.focus();
        field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      });
      expect(key("w", { metaKey: true }, field).defaultPrevented).toBe(false);
      expect(used).toEqual([]);
      act(() => field.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true })));
    }
    const legacyComposition = new KeyboardEvent("keydown", { key: "w", metaKey: true, bubbles: true, cancelable: true });
    Object.defineProperty(legacyComposition, "keyCode", { value: 229 });
    act(() => input().dispatchEvent(legacyComposition));
    expect(legacyComposition.defaultPrevented).toBe(false);
    const recorder = document.createElement("button");
    recorder.dataset.hotkeyRecording = "true";
    recorder.addEventListener("keydown", () => used.push("recorded"));
    host.append(recorder);
    expect(key("w", { metaKey: true }, recorder).defaultPrevented).toBe(false);
    expect(used).toEqual(["recorded"]);
    recorder.remove();
    expect(key("w", { metaKey: true }, input()).defaultPrevented).toBe(true);
    expect(used).toEqual(["recorded", "window hidden"]);
  });

  test.each([
    { unsaved: false, action: "with no edits" },
    { unsaved: true, action: "after confirming discard" },
  ])("a header click closes during composition $action", async ({ unsaved }) => {
    mount({ unsaved });
    const editor = host.querySelector("textarea")!;
    act(() => {
      editor.focus();
      editor.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    });
    expect(key("w", { metaKey: true }, editor).defaultPrevented).toBe(false);
    expect(used).toEqual([]);

    const close = host.querySelector<HTMLButtonElement>(".window-close")!;
    act(() => {
      close.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
      close.click();
    });
    if (unsaved) {
      expect(used).toEqual([]);
      const dialog = document.querySelector('[aria-modal="true"]')!;
      const discard = [...dialog.querySelectorAll("button")].find((button) => button.textContent === "Discard and Close")!;
      await act(async () => discard.click());
    } else {
      expect(document.activeElement).not.toBe(editor);
    }
    expect(used).toEqual(["window hidden"]);
    expect(document.querySelector('[aria-modal="true"]')).toBeNull();
  });

  test("discard confirmation starts on Cancel, preserves focus on cancel and hides on confirm", async () => {
    mount({ unsaved: true });
    const editor = host.querySelector("textarea")!;
    act(() => editor.focus());
    expect(key("w", { metaKey: true }, editor).defaultPrevented).toBe(true);
    const dialog = () => document.body.querySelector<HTMLElement>('[aria-modal="true"]');
    expect(dialog()?.getAttribute("aria-label")).toBe("Discard unsaved changes?");
    const button = (label: string) => [...dialog()!.querySelectorAll("button")].find((item) => item.textContent === label)!;
    advance(32);
    expect(document.activeElement).toBe(button("Cancel"));
    expect(key("w", { metaKey: true }, button("Cancel")).defaultPrevented).toBe(true);
    expect(used).toEqual([]);
    act(() => button("Cancel").click());
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(editor);
    key("w", { metaKey: true }, editor);
    await act(async () => button("Discard and Close").click());
    expect(used).toEqual(["window hidden"]);
    expect(dialog()).toBeNull();
  });

  test("in-flight work consumes Command+W without confirming or hiding", () => {
    mount({ closingBlocked: true, unsaved: true });
    expect(key("w", { metaKey: true }).defaultPrevented).toBe(true);
    expect(document.querySelector('[aria-modal="true"]')).toBeNull();
    expect(used).toEqual([]);
  });

  test("releasing Space before the preview module loads returns to the previous panel", async () => {
    const LazyPreview = lazy(() => import("../preview/PreviewPanel"));
    function Panels() {
      const { panel, open, closePreview } = useSidePanel();
      const space = useSpacePreview({
        enabled: true,
        onOpen: () => open("preview"),
        onClose: () => closePreview("favorites"),
      });
      return panel.kind === "preview"
        ? <LazyPreview entry={items[0]} t={key => translations.en[key as TranslationKey]} onSelection={console.error} />
        : <button onClick={() => open("favorites")} onKeyDown={event => {
          if (event.code === "Space") space.press(items[0]);
        }}>{panel.kind}</button>;
    }
    act(() => root.render(<Suspense fallback={null}><Panels /></Suspense>));
    act(() => host.querySelector("button")!.click());
    key(" ", { code: "Space" }, host.querySelector("button")!);
    act(() => {
      vi.advanceTimersByTime(260);
      expect(host.querySelector("button")?.textContent).toBe("favorites");
      window.dispatchEvent(new KeyboardEvent("keyup", { code: "Space", key: " " }));
    });
    await act(async () => { await vi.dynamicImportSettled(); });
    expect(host.querySelector("button")?.textContent).toBe("favorites");
  });

  test("tapping Space keeps the preview open until tapped again, holding it closes on release", () => {
    mount();
    key("ArrowDown");
    const down = () => key(" ", { code: "Space" });
    const up = () => key(" ", { code: "Space" }, window, "keyup");
    down(); advance(100); up();
    expect(previewed()).toBe("2");
    advance(400);
    down(); up();
    expect(previewed()).toBeUndefined();
    down(); advance(300);
    expect(previewed()).toBe("2");
    up();
    expect(previewed()).toBeUndefined();
  });

  test("closing while Space is held disarms preview before blur can restore another panel", () => {
    mount();
    key("ArrowDown");
    key(" ", { code: "Space" });
    advance(250);
    expect(previewed()).toBe("2");
    key("w", { metaKey: true });
    act(() => window.dispatchEvent(new Event("blur")));
    key(" ", { code: "Space" }, window, "keyup");
    expect(previewed()).toBeUndefined();
    expect(used).toEqual(["window hidden"]);
  });

  test("a pending search flushes once then stays safe until the results arrive", () => {
    mount();
    edit("new");
    expect(key("2", { metaKey: true }, input()).defaultPrevented).toBe(true);
    expect(applied()).toBe("new");
    expect(used).toEqual([]);

    mount({ settled: false });
    key("Enter", { shiftKey: true }, input());
    key("c", { metaKey: true }, input());
    expect(used).toEqual([]);

    mount();
    key("Enter", {}, input());
    key("Enter", { shiftKey: true }, input());
    key("c", { metaKey: true }, input());
    key("2", { metaKey: true }, input());
    expect(used).toEqual(["paste 1", "plain 1", "copy 1", "paste 2"]);
  });

  test("settled search keeps an arrow-key pick and Escape selects the top of the unfiltered list", () => {
    const selected = () => host.querySelector("output")!.dataset.selected;
    mount({ settled: false });
    edit("results");
    advance(150);
    expect(selected()).toBeUndefined();
    mount();
    expect(selected()).toBe("0");
    key("ArrowDown", {}, input());
    expect(selected()).toBe("1");
    mount({ rows: [items[1], items[0]] });
    expect(selected()).toBe("0");
    key("Enter", {}, input());
    expect(used).toEqual(["paste 2"]);
    key("Escape", {}, input());
    expect([input().value, applied(), selected()]).toEqual(["", "", "0"]);
    expect(host.querySelector("output")!.dataset.explicit).toBe("false");
  });

  test("Command+C keeps native copying for both input and page selections", () => {
    mount();
    edit("search term");
    act(() => input().select());
    expect(key("c", { metaKey: true }, input()).defaultPrevented).toBe(false);
    expect(applied()).toBe("");
    act(() => input().blur());
    const preview = host.querySelector("p")!;
    const range = document.createRange();
    range.selectNodeContents(preview);
    window.getSelection()!.addRange(range);
    expect(key("c", { metaKey: true }, preview).defaultPrevented).toBe(false);
    expect(used).toEqual([]);
  });
});

test("badges stay hidden outside the main search and disappear when a dialog opens", async () => {
  mount();
  const editor = host.querySelector("textarea")!;
  act(() => editor.focus());
  key("Meta", { metaKey: true }, editor);
  advance(300);
  expect(badges()).toBe(false);
  act(() => input().focus());
  key("Meta", { metaKey: true }, input());
  advance(300);
  expect(badges()).toBe(true);
  act(() => editor.focus());
  expect(badges()).toBe(false);
  act(() => input().focus());
  key("Meta", { metaKey: true }, input());
  advance(300);
  expect(badges()).toBe(true);
  mount({ dialogOpen: true });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(badges()).toBe(false);
  key("Meta", { metaKey: true }, input());
  advance(300);
  expect(badges()).toBe(false);
});

describe("live search", () => {
  test("only the clear button appears and it stays in place while the query changes", () => {
    mount();
    expect(document.activeElement).toBe(input());
    expect(host.querySelector(".searchbox.is-active")).toBeNull();
    const buttons = () => host.querySelectorAll(".searchbox button");
    expect(buttons()).toHaveLength(0);
    expect(host.querySelector(".search-shortcut")).toBeNull();
    edit("昨天");
    const clear = host.querySelector(".searchbox-clear");
    expect(clear?.getAttribute("aria-label")).toBe("Clear search");
    expect(buttons()).toHaveLength(1);
    edit("昨天第一次复制");
    advance(150);
    expect(host.querySelector(".searchbox.is-active")).not.toBeNull();
    expect(buttons()).toHaveLength(1);
    expect(buttons()[0]).toBe(clear);
    edit("");
    act(() => input().blur());
    expect(host.querySelector(".search-shortcut")).not.toBeNull();
  });

  test("debounces input by 150 ms and clears immediately", () => {
    mount();
    const renders = host.querySelector("output")!.dataset.renders;
    edit("a");
    advance(100);
    edit("ab");
    advance(149);
    expect(host.querySelector("output")!.dataset.renders).toBe(renders);
    expect(applied()).toBe("");
    advance(1);
    expect(applied()).toBe("ab");
    edit("abc");
    edit("");
    expect(applied()).toBe("");
    advance(150);
    expect(applied()).toBe("");
  });

  test("submitting the form applies the draft and clearing it keeps input focus", () => {
    mount();
    edit("notes");
    act(() => input().form!.requestSubmit());
    expect(applied()).toBe("notes");
    act(() => host.querySelector<HTMLButtonElement>(".searchbox-clear")!.click());
    expect([input().value, applied()]).toEqual(["", ""]);
    expect(document.activeElement).toBe(input());
  });

  test("waits through composition and immediately searches the text committed by the IME", () => {
    mount({ language: "zh" });
    expect(input().getAttribute("aria-label")).toBe("搜索");
    expect(input().placeholder).toBe("搜索");
    edit("before");
    act(() => input().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })));
    edit("zhong");
    expect(key("Enter", { isComposing: true }, input()).defaultPrevented).toBe(false);
    expect(key("Enter", {}, input()).defaultPrevented).toBe(false);
    advance(500);
    expect(applied()).toBe("");
    act(() => {
      input().value = "中";
      input().dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "中" }));
    });
    expect(input().value).toBe("中");
    expect(applied()).toBe("中");
    expect(used).toEqual([]);
  });
});

test("badges require a 300 ms hold of Command alone and hide on other keys, release, blur or batch mode", () => {
  mount();
  key("Meta", { metaKey: true });
  advance(299);
  expect(badges()).toBe(false);
  advance(1);
  expect(badges()).toBe(true);
  key("x", { metaKey: true });
  expect(badges()).toBe(false);
  key("Meta", { metaKey: true, repeat: true });
  advance(300);
  expect(badges()).toBe(false);
  key("Meta", {}, window, "keyup");

  for (const hide of [
    () => key("Meta", {}, window, "keyup"),
    () => act(() => window.dispatchEvent(new Event("blur"))),
    () => mount({ batch: true }),
  ]) {
    key("Meta", { metaKey: true });
    advance(300);
    expect(badges()).toBe(true);
    hide();
    expect(badges()).toBe(false);
  }
  key("Meta", { metaKey: true });
  advance(300);
  expect(badges()).toBe(false);
});

test("a video card highlights its matching basename and renders its current shortcut number", () => {
  const video = { ...items[0], content_type: "video", content: "/parent-only/录音 Report.MOV" };
  const renderCard = (searchTerm: string, shortcutNumber?: number) => act(() => root.render(
    <ClipboardCard
      item={video}
      t={(name) => translations.en[name as TranslationKey]}
      selected={false}
      batchMode={false}
      batchChecked={false}
      shortcutNumber={shortcutNumber}
      onPaste={noAction}
      onToggleBatch={noAction}
      onContextMenu={noAction}
      onEdit={noAction}
      onTogglePin={noAction}
      onDelete={noAction}
      onPasteAsText={noAction}
      searchTerm={searchTerm}
    />
  ));
  renderCard("report notes", 3);
  expect(host.querySelector(".card-file-name mark")?.textContent).toBe("Report");
  expect(host.querySelector(".card-app-name mark")?.textContent).toBe("Notes");
  expect(host.querySelector(".card.is-search-hit")).not.toBeNull();
  expect(host.querySelector(".card-shortcut")?.textContent).toBe("⌘3");
  renderCard("parent-only");
  expect(host.querySelector(".card-file-name")?.textContent).toBe("录音 Report.MOV");
  expect(host.querySelector("mark, .is-search-hit, .card-shortcut")).toBeNull();
});
