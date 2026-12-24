// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import AppModal from "../../shared/components/AppModal";
import type { FavoriteItem } from "../../shared/types";

const ipc = vi.hoisted(() => ({
  items: [] as FavoriteItem[],
  renames: [] as { old: string; new: string }[],
  renameError: null as string | null,
  onRename: null as null | (() => Promise<void>),
  changed: [] as (() => void)[],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, args?: { old: string; new: string }) => {
    if (command === "list_favorites") return ipc.items.map(item => ({ ...item, tags: [...item.tags] }));
    if (command === "rename_favorite_tag") {
      ipc.renames.push(args!);
      if (ipc.renameError) throw ipc.renameError;
      ipc.items = ipc.items.map(item => ({ ...item, tags: item.tags.map(tag => tag === args!.old ? args!.new : tag) }));
      await ipc.onRename?.();
    }
    return undefined;
  },
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_event: string, handler: () => void) => {
    ipc.changed.push(handler);
    return () => {};
  },
}));

const { default: FavoritesPanel } = await import("./FavoritesPanel");
const { useFavoriteLibrary } = await import("./useFavoriteSearch");

const t = (key: string) => translations.en[key as TranslationKey];
const favorite = (id: number, tags: string[]): FavoriteItem => ({
  id, content_type: "text", content: `item ${id}`, preview: `item ${id}`, source_app: "Notes",
  sort_order: id, created_at: id, paths: [], title: "", tags,
});

let host: HTMLDivElement;
let root: Root;
let toasts: string[];

const settle = () => act(async () => {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
});
const dialog = () => document.querySelector<HTMLElement>("[role='dialog']");
const input = () => dialog()!.querySelector<HTMLInputElement>("input")!;
const submit = () => dialog()!.querySelector<HTMLButtonElement>("button[type='submit']")!;
const type = (value: string) => act(() => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), value);
  input().dispatchEvent(new Event("input", { bubbles: true }));
});
const button = (label: string) => [...host.querySelectorAll<HTMLButtonElement>("button")]
  .find(element => element.textContent === label)!;

const openRename = async (tag: string) => {
  await act(async () => button(tag).click());
  // Keyboard users reach the button with Tab, so it holds focus when pressed.
  await act(async () => { button(t("rename_tag")).focus(); button(t("rename_tag")).click(); });
  await act(async () => { await new Promise(resolve => requestAnimationFrame(() => resolve(null))); });
};

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, { __TAURI_INTERNALS__: {} });
  ipc.items = [favorite(1, ["work"]), favorite(2, ["Other"])];
  ipc.renames = [];
  ipc.renameError = null;
  ipc.onRename = null;
  ipc.changed = [];
  toasts = [];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  function Panel() {
    const library = useFavoriteLibrary(true);
    return <FavoritesPanel library={library} hidden={false} t={t} requestRemoval={() => {}} onPasteFailed={() => {}}
      afterPaste={() => {}} pushToast={message => toasts.push(message)} />;
  }
  act(() => root.render(<Panel />));
  await settle();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

test("a dialog without a panel class still gets the panel surface, without repeating classes", () => {
  act(() => root.render(<AppModal open onClose={() => {}}>body</AppModal>));
  expect(dialog()!.className).toBe("modal-panel glass-popover");
  act(() => root.render(<AppModal open onClose={() => {}} panelClassName="modal-panel glass-popover extra">body</AppModal>));
  expect(dialog()!.className).toBe("modal-panel glass-popover extra");
});

test("the rename dialog has its panel surface, a title and the tag selected for editing", async () => {
  await openRename("work");
  expect(dialog()!.classList).toContain("glass-popover");
  expect(dialog()!.querySelector(".modal-title")?.textContent).toBe(t("rename_tag"));
  expect(input().value).toBe("work");
  expect(document.activeElement).toBe(input());
  expect([input().selectionStart, input().selectionEnd]).toEqual([0, 4]);
});

test("an unchanged name cannot be submitted, but a change of case can", async () => {
  await openRename("work");
  expect(submit().disabled).toBe(true);
  type("Work");
  expect(submit().disabled).toBe(false);
});

test("a name over the length limit is refused instead of shortened", async () => {
  await openRename("work");
  type("x".repeat(24) + "😀");
  await act(async () => submit().click());
  expect(ipc.renames).toEqual([]);
  expect(toasts).toEqual([t("favorite_tag_too_long")]);
  expect(input().value).toBe("x".repeat(24) + "😀");
});

test("renaming keeps the tag selected and focus on the panel when the list refreshes first", async () => {
  await openRename("work");
  const opener = button(t("rename_tag"));
  // The backend announces the change before the rename call resolves.
  ipc.onRename = async () => {
    ipc.changed.forEach(handler => handler());
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  };
  type("project");
  await act(async () => submit().click());
  await settle();
  expect(ipc.renames).toEqual([{ old: "work", new: "project" }]);
  expect(dialog()).toBeNull();
  expect(button("project").getAttribute("aria-pressed")).toBe("true");
  expect(opener.isConnected).toBe(true);
  expect(document.activeElement).toBe(opener);
});

test("a failed rename keeps the dialog open with the typed name", async () => {
  ipc.renameError = "favorite_rename_failed";
  await openRename("work");
  type("project");
  await act(async () => submit().click());
  await settle();
  expect(dialog()).not.toBeNull();
  expect(input().value).toBe("project");
  expect(toasts).toEqual([t("favorite_rename_failed")]);
});
