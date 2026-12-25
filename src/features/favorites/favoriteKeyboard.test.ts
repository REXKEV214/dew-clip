// @vitest-environment happy-dom
import { expect, test } from "vitest";
import { favoriteKey } from "./favoriteKeyboard";

test("navigation, paste, plain paste, copy and delete apply to the selected visible favorite", () => {
  const press = (key: string, selected: number, mods: KeyboardEventInit = {}) =>
    favoriteKey(new KeyboardEvent("keydown", { key, ...mods }), 3, selected);
  expect(press("ArrowDown", -1)).toEqual({ type: "select", index: 0 });
  expect(press("ArrowDown", 0)).toEqual({ type: "select", index: 1 });
  expect(press("ArrowUp", 2)).toEqual({ type: "select", index: 1 });
  expect(press("Enter", 1)).toEqual({ type: "paste", index: 1 });
  expect(press("Enter", 1, { repeat: true })).toBeNull();
  expect(press("Enter", 1, { shiftKey: true })).toEqual({ type: "plain", index: 1 });
  expect(press("c", 1, { metaKey: true })).toEqual({ type: "copy", index: 1 });
  expect(press("Backspace", 1, { metaKey: true })).toEqual({ type: "delete", index: 1 });
  expect(press("Backspace", 1, { metaKey: true, repeat: true })).toBeNull();
  expect(press("e", 1, { metaKey: true })).toEqual({ type: "edit", index: 1 });
  expect(press("k", 1, { metaKey: true })).toEqual({ type: "menu", index: 1 });
  expect(press("3", -1, { metaKey: true })).toEqual({ type: "paste", index: 2 });
  expect(press("9", 1, { metaKey: true })).toBeNull();
  expect(press("Enter", 1, { isComposing: true })).toBeNull();
});
