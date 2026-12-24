// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { act, lazy, Profiler, Suspense, useRef, useState, useSyncExternalStore, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { installBrowserAcceleratorBlocker } from "../../shared/lib/blockBrowserAccelerators";
import type { ClipboardEntry, Locale } from "../../shared/types";
import ClipboardCard from "../clipboard/ClipboardCard";
import TypeTabs from "./TypeTabs";
import PreviewPanel from "../preview/PreviewPanel";
import AppHeader from "./AppHeader";
import { HistorySearchBox, type SearchBoxHandle } from "./SearchBox";
import HistoryFilters from "./HistoryFilters";
import { useHistoryFilters } from "./useHistoryFilters";
import { useKeyboard } from "./useKeyboard";
import { useSidePanel } from "./useSidePanel";
import { useHistorySelection } from "./useHistorySelection";
import { useLiveSearchController } from "../../shared/hooks/useLiveSearch";
import { useShortcutBadges } from "./useShortcutBadges";
import { useWindowClose } from "./useWindowClose";
import { useOverlays } from "./useOverlays";
import { ConfirmDialog } from "../../shared/components/Overlays";
import AppModal from "../../shared/components/AppModal";
import { useSpacePreview } from "../preview/useSpacePreview";

const previewImage = `data:image/png;base64,${readFileSync("src/assets/logo.png").toString("base64")}`;
const items: ClipboardEntry[] = [
  { id: 1, content_type: "text", content: "First", source_app: "Notes", timestamp: 1, preview: "", is_pinned: false },
  { id: 2, content_type: "text", content: "Second", source_app: "Notes", timestamp: 2, preview: "", is_pinned: false },
];
const noAction = () => {};
let host: HTMLDivElement;
let root: Root;
let uninstall: () => void;
let used: string[];
let commits: string[];

function SelectionOutput({ model, text, badges, renders }: {
  model: ReturnType<typeof useHistorySelection>; text: string; badges: boolean; renders: number;
}) {
  useSyncExternalStore(model.selection.subscribe, model.selection.get);
  return <output data-badges={badges} data-selected={model.getSelectedIndex() ?? undefined} data-renders={renders}>{text}</output>;
}

const Harness = ({
  blocked = false, batch = false, settled = true, language = "en", rows = items,
  unsaved = false, closingBlocked = false, dialogOpen = false, panel = null, profile = false,
}: {
  profile?: boolean; blocked?: boolean; batch?: boolean; settled?: boolean; language?: Locale; rows?: ClipboardEntry[];
  unsaved?: boolean; closingBlocked?: boolean; dialogOpen?: boolean; panel?: "favorites" | "queue" | null;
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
  const model = useHistorySelection(
    rows, search.search, null, Boolean(search.search) && !pending && !batch
  );
  const { getSelectedIndex, setSelectedIndex, clearSelection } = model;
  const clear = () => {
    search.clear();
    clearSelection();
  };
  const [previewOpen, setPreviewOpen] = useState(false);
  const cancelPreview = useSpacePreview({
    open: previewOpen,
    enabled: true,
    items: rows,
    get selectedIndex() { return getSelectedIndex(); },
    onOpen: () => { setPreviewOpen(true); used.push("preview opened"); },
    onClose: () => { setPreviewOpen(false); used.push("panel restored"); },
  });
  const windowClose = useWindowClose({
    t, openConfirm, closeConfirm,
    blocked: () => closingBlocked,
    hasUnsavedChanges: () => unsaved,
    hideWindow: async () => {
      cancelPreview.current();
      used.push("window hidden");
    },
  });
  useKeyboard({
    items: rows,
    enabled: !batch && !blocked,
    get selectedIndex() { return getSelectedIndex(); },
    setSelectedIndex,
    typeFilter: null,
    setTypeFilter: (type) => used.push(`type ${type}`),
    paste: (entry) => used.push(`paste ${entry.id}`),
    pastePlain: (entry) => used.push(`plain ${entry.id}`),
    copy: (entry) => used.push(`copy ${entry.id}`),
    remove: noAction,
    focusSearch: () => field.current?.focus(),
    openSettings: () => used.push("settings opened"),
    searchPending: () => search.getDraft().trim() !== search.search || !settled,
    flushSearch: () => search.flush(search.getDraft()),
    isSearchComposing: search.isComposing,
    ...windowClose,
    dismiss: () => {
      clear();
      return true;
    },
    panel: batch ? "batch" : panel,
    blocked,
    batchCount: 0,
    canSelectAll: settled,
    startBatchSelectAll: noAction,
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
          onClear={clear}
          settled={settled}
        /></Profiler>
      </HistoryFilters>
      {profile && <>
        <Profiler id="tabs" onRender={(id) => commits.push(id)}><TypeTabs t={t} value={null} onChange={noAction} /></Profiler>
        <Profiler id="preview" onRender={(id) => commits.push(id)}>
          <PreviewPanel t={t} entry={{ ...items[0]!, content_type: "image", content: previewImage }} />
        </Profiler>
      </>}
      <SelectionOutput model={model} text={search.search} badges={badges} renders={renders.current} />
      <p>Preview text</p>
      <textarea aria-label="Editor" />
      <AppModal open={dialogOpen} onClose={noAction} ariaLabel="Open dialog"><button>Close</button></AppModal>
      <ConfirmDialog state={confirmDialog} confirmLabel={confirmDialog.confirmLabel ?? t("confirm")}
        cancelLabel={t("cancel")} onClose={closeConfirm} />
    </>
  );
};

const mount = (options: ComponentProps<typeof Harness> = {}) => act(() => root.render(<Harness {...options} />));
const input = () => host.querySelector("input")!;
const applied = () => host.querySelector("output")!.textContent;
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
  settings.focus();
  expect(key("Enter", {}, settings).defaultPrevented).toBe(false);
  expect(used).toEqual([]);
  key("Enter", {}, input());
  expect(used).toEqual(["paste 1"]);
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

test("Tab cycles types in search and closing filters restores focus without clearing text", () => {
  mount();
  edit("Notes");
  act(() => input().focus());
  expect(key("Tab", {}, input()).defaultPrevented).toBe(true);
  expect(key("Tab", { shiftKey: true }, input()).defaultPrevented).toBe(true);
  expect(used).toEqual(["type text", "type code"]);
  expect(document.activeElement).toBe(input());
  const trigger = host.querySelector<HTMLButtonElement>(".history-filter-trigger")!;
  act(() => { trigger.focus(); trigger.click(); });
  const field = document.querySelector<HTMLInputElement>('[role="combobox"]')!;
  expect(field).not.toBeNull();
  key("Escape", {}, field);
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(document.activeElement).toBe(input());
  expect(input().value).toBe("Notes");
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

describe("the WebView keyboard listeners", () => {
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
    for (const name of ["r", "g", "F3"]) {
      expect(key(name, { metaKey: name !== "F3" }).defaultPrevented).toBe(true);
      expect(document.activeElement).not.toBe(input());
    }
    for (const mods of [{ shiftKey: true }, { altKey: true }, { isComposing: true }]) {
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
      const { panel, requestedKind, open, closePreview } = useSidePanel();
      useSpacePreview({
        enabled: true, items, selectedIndex: 0,
        get open() { return requestedKind.current === "preview"; },
        onOpen: () => open("preview"),
        onClose: () => closePreview("favorites"),
      });
      return panel.kind === "preview"
        ? <LazyPreview entry={items[0]} t={key => translations.en[key as TranslationKey]} />
        : <button onClick={() => open("favorites")}>{panel.kind}</button>;
    }
    act(() => root.render(<Suspense fallback={null}><Panels /></Suspense>));
    act(() => host.querySelector("button")!.click());
    expect(key(" ", { code: "Space" }).defaultPrevented).toBe(true);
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
    expect(used).toEqual(["preview opened"]);
    advance(400);
    down(); up();
    expect(used).toEqual(["preview opened", "panel restored"]);
    down(); advance(300);
    expect(used[2]).toBe("preview opened");
    up();
    expect(used[3]).toBe("panel restored");
  });

  test("closing while Space is held disarms preview before blur can restore another panel", () => {
    mount();
    key("ArrowDown");
    key(" ", { code: "Space" });
    advance(250);
    expect(used).toEqual(["preview opened"]);
    key("w", { metaKey: true });
    act(() => window.dispatchEvent(new Event("blur")));
    key(" ", { code: "Space" }, window, "keyup");
    expect(used).toEqual(["preview opened", "window hidden"]);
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

  test("settled search picks the first result, keeps an arrow-key pick and clears both with Escape", () => {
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
    expect([input().value, applied(), selected()]).toEqual(["", "", undefined]);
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

  test("the button flushes a new term and collapses the settled search", () => {
    mount();
    edit("notes");
    const submit = host.querySelector<HTMLButtonElement>(".searchbox-button")!;
    expect(submit.getAttribute("aria-label")).toBe("Search");
    act(() => submit.form!.requestSubmit(submit));
    expect(applied()).toBe("notes");
    expect(submit.getAttribute("aria-label")).toBe("Close search");
    act(() => submit.click());
    expect([input().value, applied()]).toEqual(["", ""]);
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
