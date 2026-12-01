// @vitest-environment happy-dom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import AppModal from "../../shared/components/AppModal";
import { useKeyboard } from "../app/useKeyboard";
import { useShortcutBadges } from "../app/useShortcutBadges";
import AddFavoriteDialog, {
  AddFavoriteFields, favoriteFailureMessage, favoriteSaveRequest, favoriteSuccessMessages,
} from "./AddFavoriteDialog";

const t = (key: string) => translations.en[key as TranslationKey];
const phrase = { content_type: "text", text: "Useful phrase", paths: [] };
const entry = {
  id: -1, created_at: 12, content: phrase.text, content_type: phrase.content_type,
  preview: phrase.text, timestamp: 12, source_app: "Notes", is_pinned: false, tags: [],
};
const prepared = { version: { source_fingerprint: "original", existing: null }, tags: [], source: phrase };

let host: HTMLDivElement;
let root: Root;
let saved: { title: string; tags: string[] }[];
let notices: string[];

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  saved = [];
  notices = [];
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

const dialog = () => document.querySelector<HTMLElement>('[aria-modal="true"]');
const input = (name: string) => dialog()!.querySelector<HTMLInputElement>(`input[aria-label="${name}"]`)!;
const button = (name: string) => Array.from(dialog()!.querySelectorAll("button"))
  .find((element) => (element.getAttribute("aria-label") ?? element.textContent?.trim()) === name)!;

const edit = (field: HTMLInputElement, value: string) => act(() => {
  field.focus();
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, value);
  field.dispatchEvent(new Event("input", { bubbles: true }));
});

const press = (key: string, options: KeyboardEventInit = {}) => act(() => {
  document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", {
    key, bubbles: true, cancelable: true, ...options,
  }));
});

type Props = Parameters<typeof AddFavoriteFields>[0];
const renderFields = (props: Partial<Props> = {}) => act(() => root.render(
  <AppModal open onClose={() => notices.push("closed")}>
    <AddFavoriteFields
      prepared={prepared} saving={false} t={t}
      pushToast={(text) => notices.push(text)} onClose={() => notices.push("closed")}
      onSave={(title, tags) => saved.push({ title, tags })}
      {...props}
    />
  </AppModal>,
));

test("focuses the title and saves an empty title and tags with Return", () => {
  renderFields();
  expect(document.activeElement).toBe(input(t("favorites_title_label")));
  press("Enter");
  expect(saved).toEqual([{ title: "", tags: [] }]);
  act(() => dialog()!.focus());
  press("Enter", { metaKey: true });
  expect(saved).toHaveLength(2);
});

test("the tag field follows the title and commits commas, Return, suggestions and the save draft", () => {
  renderFields({ prepared: { ...prepared, tags: ["Work"] } });
  expect(Array.from(dialog()!.querySelectorAll("input, button")).slice(0, 2))
    .toEqual([input("Title"), input("Tags")]);
  const field = input("Tags");
  edit(field, "one");
  press(",");
  edit(field, "two");
  press("，");
  edit(field, "three");
  press("Enter");
  press("Backspace");
  act(() => button("Add tag Work").click());
  edit(input("Title"), "  Greeting  ");
  edit(field, "draft");
  press("Enter", { metaKey: true });
  expect(saved).toEqual([{ title: "Greeting", tags: ["one", "two", "Work", "draft"] }]);
});

test("an empty tag field saves and an existing favorite has prefilled fields and a Save action", () => {
  renderFields({ prepared: {
    ...prepared, version: { ...prepared.version, existing: { id: 1, created_at: 22, title: "Saved title", tags: ["Work"] } },
  } });
  expect(input("Title").value).toBe("Saved title");
  expect(dialog()!.textContent).toContain(t("favorites_existing_hint"));
  expect(button("Save")).toBeDefined();
  act(() => input("Tags").focus());
  press("Enter");
  expect(saved).toEqual([{ title: "Saved title", tags: ["Work"] }]);
});

test("the tag limit reports the error while keeping Backspace available", () => {
  renderFields({ prepared: {
    ...prepared, version: { ...prepared.version, existing: {
      id: 1, created_at: 22, title: "", tags: Array.from({ length: 8 }, (_, index) => `Tag ${index}`),
    } },
  } });
  const field = input("Tags");
  edit(field, "too many");
  press("Enter");
  expect(notices).toEqual([t("favorites_tag_limit")]);
  expect(saved).toEqual([]);
  edit(field, "");
  press("Backspace");
  expect(dialog()!.querySelectorAll(".favorite-tag-chip")).toHaveLength(7);
});

test("composing Return, commas and Escape leave the draft and dialog alone", () => {
  renderFields();
  const field = input("Tags");
  edit(field, "reading");
  for (const key of ["Enter", ",", "，", "Escape"]) press(key, { isComposing: true });
  press("Enter", { metaKey: true, isComposing: true });
  const legacyEscape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  Object.defineProperty(legacyEscape, "keyCode", { value: 229 });
  act(() => field.dispatchEvent(legacyEscape));
  expect(field.value).toBe("reading");
  expect(dialog()!.querySelector(".favorite-tag-chip")).toBeNull();
  expect(saved).toEqual([]);
  expect(notices).toEqual([]);
  press("Escape");
  expect(notices).toEqual(["closed"]);
});

test("saving locks the controls and a refreshed favorite keeps the draft and restores focus", () => {
  renderFields();
  edit(input("Title"), "Draft title");
  edit(input("Tags"), "draft tag");
  press("Enter", { metaKey: true });
  renderFields({ saving: true });
  expect(button(t("favorites_saving")).disabled).toBe(true);
  expect(button("Cancel").disabled).toBe(true);
  expect(input("Title").disabled).toBe(true);
  expect(input("Tags").disabled).toBe(true);
  button(t("favorites_saving")).click();
  expect(saved).toHaveLength(1);

  renderFields({ changed: true, prepared: {
    ...prepared, version: { source_fingerprint: "current", existing: {
      id: 1, created_at: 23, title: "Edited elsewhere", tags: ["latest"],
    } },
  } });
  expect(input("Title").value).toBe("Draft title");
  expect(dialog()!.textContent).toContain("draft tag");
  expect(dialog()!.textContent).toContain(t("favorite_changed"));
  expect(dialog()!.textContent).toContain("Edited elsewhere");
  expect(document.activeElement).toBe(input("Tags"));
  press("Enter");
  expect(saved).toEqual(Array(2).fill({ title: "Draft title", tags: ["draft tag"] }));
});

test("preflight shows a cancellable loading state and a real unavailable-runtime error leaves only Cancel", async () => {
  function Host() {
    const [open, setOpen] = useState(true);
    return open && <AddFavoriteDialog entry={entry} heading="Add to Favorites"
      t={t} pushToast={(text) => notices.push(text)} onClose={() => setOpen(false)} />;
  }
  act(() => root.render(<Host />));
  expect(dialog()!.textContent).toContain(t("loading"));
  expect(dialog()!.querySelector("input")).toBeNull();
  press("Enter");
  expect(dialog()).not.toBeNull();
  await act(async () => {});
  expect(dialog()!.querySelector('[role="alert"]')?.textContent).toContain(t("save_failed"));
  expect(Array.from(dialog()!.querySelectorAll("button")).map((element) => element.textContent)).toEqual(["Cancel"]);
  act(() => button("Cancel").click());
  expect(dialog()).toBeNull();
});

test("closing during preflight discards the response", async () => {
  function Host() {
    const [open, setOpen] = useState(true);
    return open && <AddFavoriteDialog entry={entry} heading="Add to Favorites"
      t={t} pushToast={(text) => notices.push(text)} onClose={() => setOpen(false)} />;
  }
  act(() => root.render(<Host />));
  act(() => button("Cancel").click());
  await act(async () => {});
  expect(dialog()).toBeNull();
  expect(notices).toEqual([]);
});

test("a save conflict re-prepares the same capture before resubmitting the preserved draft", async () => {
  const initial = {
    ...prepared,
    version: { source_fingerprint: "original", existing: { id: 1, created_at: 13, title: "Old title", tags: [] } },
  };
  const refreshed = {
    tags: ["Latest"],
    source: { ...phrase, text: "Edited phrase" },
    version: { source_fingerprint: "current", existing: { id: 2, created_at: 15, title: "Latest title", tags: ["Latest"] } },
  };
  let resolveRefresh!: (value: typeof refreshed) => void;
  const refresh = new Promise<typeof refreshed>((resolve) => { resolveRefresh = resolve; });
  const requests: [string, unknown][] = [];
  let closed = false;
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke: async (command: string, args: unknown) => {
      if (command === "acquire_blur_guard" || command === "release_blur_guard") return;
      requests.push([command, args]);
      if (command === "prepare_favorite_from_entry") return requests.length === 1 ? initial : refresh;
      if (requests.length === 2) throw "[validation] favorite_changed";
      return { updated_existing: true, tags_truncated: false };
    },
  });
  await act(async () => root.render(
    <AddFavoriteDialog entry={entry} heading="Add to Favorites" t={t} pushToast={(text) => notices.push(text)}
      onClose={() => { closed = true; }} />,
  ));
  edit(input("Title"), "My draft");
  edit(input("Tags"), "my tag");
  await act(async () => { press("Enter", { metaKey: true }); });

  const identity = { id: entry.id, createdAt: entry.created_at };
  expect(requests).toEqual([
    ["prepare_favorite_from_entry", identity],
    ["add_favorite_from_entry", { ...identity, version: initial.version, title: "My draft", tags: ["my tag"], updateExisting: true }],
    ["prepare_favorite_from_entry", identity],
  ]);
  expect(button(t("favorites_saving")).disabled).toBe(true);
  expect(dialog()!.textContent).toContain(phrase.text);
  press("Enter", { metaKey: true });
  expect(requests).toHaveLength(3);

  await act(async () => { resolveRefresh(refreshed); });
  expect(button("Save").disabled).toBe(false);
  expect(dialog()!.textContent).toContain("Edited phrase");
  expect(dialog()!.textContent).toContain("Latest title");
  expect(dialog()!.textContent).toContain(t("favorite_changed"));
  expect(input("Title").value).toBe("My draft");
  expect(dialog()!.querySelector(".favorite-tag-chip")?.textContent).toContain("my tag");
  expect(document.activeElement).toBe(input("Tags"));
  await act(async () => { button("Save").click(); });
  expect(requests[3]).toEqual([
    "add_favorite_from_entry",
    { ...identity, version: refreshed.version, title: "My draft", tags: ["my tag"], updateExisting: true },
  ]);
  expect(requests).toHaveLength(4);
  expect(closed).toBe(true);
  expect(notices).toEqual([t("update_favorite_ok")]);
});

test("a record removed before conflict refresh leaves the draft visible and Save disabled", async () => {
  const requests: string[] = [];
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke: async (command: string) => {
      if (command === "acquire_blur_guard" || command === "release_blur_guard") return;
      requests.push(command);
      if (requests.length === 1) return prepared;
      if (command === "add_favorite_from_entry") throw "favorite_changed";
      throw "[validation] favorite_entry_missing";
    },
  });
  await act(async () => root.render(
    <AddFavoriteDialog entry={entry} heading="Add to Favorites" t={t} pushToast={(text) => notices.push(text)}
      onClose={() => notices.push("closed")} />,
  ));
  edit(input("Title"), "Keep my draft");
  await act(async () => { press("Enter"); });
  expect(requests).toEqual(["prepare_favorite_from_entry", "add_favorite_from_entry", "prepare_favorite_from_entry"]);
  expect(dialog()!.querySelector('[role="alert"]')?.textContent).toBe(t("favorite_entry_missing"));
  expect(input("Title").value).toBe("Keep my draft");
  expect(button("Add").disabled).toBe(true);
  expect(button("Cancel").disabled).toBe(false);
  press("Enter");
  expect(requests).toHaveLength(3);
});

test("the save request includes the history identity and enables replacement only after an existing favorite was read", () => {
  const source = { id: -1, createdAt: 12 };
  const existing = { id: 1, created_at: 23, title: "Original", tags: ["old"] };
  const version = { source_fingerprint: "source", existing };
  expect(favoriteSaveRequest(source, version, "New", ["new"])).toEqual({
    ...source, title: "New", tags: ["new"], version, updateExisting: true,
  });
  expect(favoriteSaveRequest(source, { ...version, existing: null }, "", []).updateExisting).toBe(false);
});

test("save feedback distinguishes adds, updates, dropped tags and recoverable errors", () => {
  expect(favoriteSuccessMessages({ updated_existing: false, tags_truncated: false }, t))
    .toEqual({ saved: t("add_favorite_ok"), warning: null });
  expect(favoriteSuccessMessages({ updated_existing: true, tags_truncated: true }, t))
    .toEqual({ saved: t("update_favorite_ok"), warning: t("favorite_tags_truncated") });
  for (const code of ["favorite_too_large", "file_missing", "favorite_entry_missing"]) {
    expect(favoriteFailureMessage(`[validation] ${code}`, t)).toBe(t(code));
  }
  expect(favoriteFailureMessage("[db] locked", t)).toContain("locked");
});

test("an open favorite dialog keeps list shortcuts and badges inactive", async () => {
  vi.useFakeTimers();
  const actions: string[] = [];
  const record = (action: string) => () => { actions.push(action); };
  function Host({ open }: { open: boolean }) {
    useKeyboard({
      items: [entry], enabled: true, selectedIndex: 0, setSelectedIndex: record("select"),
      typeFilter: null, setTypeFilter: record("filter"), paste: record("paste"), pastePlain: record("paste plain"),
      copy: record("copy"), remove: record("remove"), focusSearch: record("search"), searchPending: () => false,
      flushSearch: record("search"), isSearchComposing: () => false, isComposing: () => false,
      requestCloseWindow: record("close"), dismiss: () => false, panel: null, blocked: false, batchCount: 0,
      canSelectAll: true, startBatchSelectAll: record("batch"), toggleSelectAll: record("batch"), requestBatchDelete: record("delete batch"),
    });
    const badges = useShortcutBadges(!open);
    return <>{badges && <span>⌘1</span>}{open && <AppModal open onClose={record("close")}><p>Loading</p></AppModal>}</>;
  }
  act(() => root.render(<Host open={false} />));
  press("Meta", { metaKey: true });
  await act(async () => { await vi.advanceTimersByTimeAsync(300); });
  expect(host.textContent).toBe("⌘1");
  act(() => root.render(<Host open />));
  expect(host.textContent).toBe("");
  press("Meta", { metaKey: true });
  await act(async () => { await vi.advanceTimersByTimeAsync(300); });
  press("1", { metaKey: true });
  press("a", { metaKey: true });
  press("Enter");
  expect(host.textContent).toBe("");
  expect(actions).toEqual([]);
});
