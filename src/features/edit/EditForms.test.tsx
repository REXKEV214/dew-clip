// @vitest-environment happy-dom
import { readFileSync, statSync } from "node:fs";
import { act, createRef, useLayoutEffect, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { installBrowserAcceleratorBlocker } from "../../shared/lib/blockBrowserAccelerators";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { textPasteRequest } from "../../shared/lib/clipboardText";
import type { ClipboardEntry } from "../../shared/types";
import { hasOpenDialog } from "../app/useKeyboard";
import { useOverlays } from "../app/useOverlays";
import { stoppedPasteMessage, usePasteActions } from "../app/usePasteActions";
import { useSidePanel } from "../app/useSidePanel";
import { useWindowClose, type UnsavedChangesHandle } from "../app/useWindowClose";
import { TranslateForm, useTranslation } from "../translate/TranslatePanel";
import { EditForm, type EditPanelHandle } from "./EditPanel";
import { joinedPasteRequest, joinLinesMenu, pasteJoinedLines } from "./joinLinesPaste";

const t = (key: string) => translations.en[key as TranslationKey];
const file = statSync("README.md");
const full = readFileSync("README.md", "utf8");
const excerpt = Array.from(full).slice(0, 2000).join("").replace(/\n/g, " ");
const entry: ClipboardEntry = {
  id: file.ino, created_at: file.birthtimeMs, timestamp: file.mtimeMs, source_app: "Git", is_pinned: false,
  content: excerpt + "... [Truncated for speed]", content_type: "rich_text", preview: excerpt.slice(0, 160),
};
const original = t("history_retention_hint");
const breakAt = original.indexOf(" ", Math.floor(original.length / 2));
const wrapped = original.slice(0, breakAt) + "\n" + original.slice(breakAt + 1);
const edit = createRef<EditPanelHandle>();
const translation = createRef<UnsavedChangesHandle>();
const field = () => host.querySelector("textarea")!;
const join = () => host.querySelector<HTMLButtonElement>(".is-compact")!;
const messages = () => host.querySelector("output")!.textContent;

function Panel({ kind, initial }: { kind: "edit" | "translate"; initial: string | null }) {
  const { panel, open, close, restore } = useSidePanel();
  useLayoutEffect(() => { open(kind); }, [kind, open]);
  const { pushToast, toasts, openConfirm, closeConfirm, confirmDialog } = useOverlays(t);
  const settings = { t, pushToast, deleteAfterPaste: true, moveToTopAfterPaste: true };
  const { failed } = usePasteActions({ ...settings, openConfirm, closeConfirm, hiddenAt: useRef(null), afterPaste: close });
  const windowClose = useWindowClose({
    t, blocked: hasOpenDialog, hasUnsavedChanges: () => Boolean(edit.current?.hasUnsavedChanges() ||
      translation.current?.hasUnsavedChanges()), hideWindow: close, openConfirm, closeConfirm,
  });
  const props = { ...settings, entry, onClose: close, afterPaste: close, onPasteFailed: failed };
  const translator = useTranslation(t, "apple", "");
  return <>
    {panel.kind === "edit" && <EditForm {...props} ref={edit} initialText={initial} onRestore={restore}
      isComposing={windowClose.isComposing} />}
    {panel.kind === "translate" && <TranslateForm {...props} ref={translation} initialSource={initial} translation={translator} />}
    <output>{toasts.map(toast => toast.msg)}{confirmDialog.show && confirmDialog.message}</output>
  </>;
}

let host: HTMLDivElement;
let root: Root;
let uninstall: () => void;
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  uninstall = installBrowserAcceleratorBlocker();
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  uninstall();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

const show = (kind: "edit" | "translate", initial: string | null) =>
  act(() => root.render(<Panel kind={kind} initial={initial} />));

function typeIn(input: HTMLTextAreaElement, text: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const shortcut = (key: string, options: KeyboardEventInit = {}) => field().dispatchEvent(
  new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, metaKey: true, ...options })
);

test("正文载入才聚焦，长文的插入点和滚动位置在开头，按钮有快捷键提示", () => {
  show("edit", null);
  expect(field().disabled).toBe(true);
  expect(join().disabled).toBe(true);
  field().scrollTop = 200;
  show("edit", full);
  expect(document.activeElement).toBe(field());
  expect([field().selectionStart, field().selectionEnd, field().scrollTop]).toEqual([0, 0, 0]);
  expect(field().value).toBe(full);
  expect(host.querySelector<HTMLButtonElement>(".is-primary")!.title).toContain("⌘↩");
  expect(host.querySelector("button[title*='⌘S']")!.textContent).toBe(t("edit_save"));
});

test.each(["edit", "translate"] as const)("%s 合并和还原不算手动编辑，输入新文字后不再还原旧值", kind => {
  show(kind, wrapped);
  const panel = kind === "edit" ? edit : translation;
  expect(join().textContent).toBe(t("join_lines"));
  act(() => join().click());
  expect(field().value).toBe(original);
  expect(join().textContent).toBe(t("undo_join"));
  expect(panel.current?.hasUnsavedChanges()).toBe(false);
  act(() => join().click());
  expect(field().value).toBe(wrapped);
  act(() => join().click());
  typeIn(field(), t("storage_limit_hint"));
  expect(join().textContent).toBe(t("join_lines"));
  expect(join().disabled).toBe(true);
  expect(panel.current?.hasUnsavedChanges()).toBe(true);
  const revised = wrapped + "\n\n" + t("storage_limit_hint");
  typeIn(field(), revised);
  act(() => join().click());
  expect(panel.current?.hasUnsavedChanges()).toBe(true);
  act(() => join().click());
  expect(field().value).toBe(revised);
});

test("只有标题、分段、缩进或制表符，没有可合并的换行时按钮不可用", () => {
  show("edit", t("history_retention") + "\n" + original);
  expect(join().disabled).toBe(true);
  for (const divider of ["\n\n", "\n    ", "\n\t", "\n　　"]) {
    typeIn(field(), original + divider + original);
    expect(join().disabled).toBe(true);
  }
});

test("翻译面板保持原有焦点，改写原文不发起翻译或覆盖已有译文", async () => {
  show("translate", wrapped);
  expect(document.activeElement).not.toBe(field());
  const result = host.querySelectorAll("textarea")[1];
  typeIn(result, translations.zh.history_retention_hint);
  act(() => join().click());
  expect(field().value).toBe(original);
  expect(result.value).toBe(translations.zh.history_retention_hint);
  expect(translation.current?.hasUnsavedChanges()).toBe(true);
  // 浏览器环境没有原生翻译命令，手动请求之后才会出现错误。
  await act(async () => host.querySelector<HTMLButtonElement>(".translate-run button")!.click());
  expect(result.classList.contains("has-error")).toBe(true);
});

test("组字期间、长按及组合修饰键都不会保存或粘贴", async () => {
  show("edit", wrapped);
  await act(async () => {
    field().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    shortcut("s");
    shortcut("Enter");
    field().dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    for (const mods of [{ isComposing: true }, { shiftKey: true }, { repeat: true }, { altKey: true }, { ctrlKey: true }]) {
      shortcut("s", mods);
      shortcut("Enter", mods);
    }
  });
  expect(messages()).toBe("");
  expect(field().value).toBe(wrapped);
});

test("⌘S 进入保存，保存失败仍保留编辑内容", async () => {
  show("edit", original);
  typeIn(field(), wrapped);
  await act(async () => { shortcut("s"); });
  expect(messages()).toContain(t("save_failed"));
  expect(field().value).toBe(wrapped);
  expect(edit.current?.hasUnsavedChanges()).toBe(true);
});

test("临时粘贴只提交当前纯文本，保存并粘贴和翻译才带上原记录及粘贴选项", () => {
  expect(textPasteRequest(original)).toEqual({ text: original });
  const settings = { entry, deleteAfterPaste: true, moveToTopAfterPaste: true };
  expect(textPasteRequest(original, settings)).toEqual({
    text: original, source: entryKey(entry), deleteAfterUse: true, moveToTop: true,
  });
  const pinned = { ...entry, is_pinned: true };
  expect(textPasteRequest(original, { ...settings, entry: pinned }).deleteAfterUse).toBe(false);
});

test.each(["⌘↩", "主按钮"])("%s 直接请求粘贴，无原生命令时保留修改和面板", async trigger => {
  show("edit", original);
  typeIn(field(), wrapped);
  await act(async () => {
    if (trigger === "主按钮") host.querySelector<HTMLButtonElement>(".is-primary")!.click();
    else shortcut("Enter");
  });
  expect(messages()).toContain(t("copy_failed"));
  expect(messages()).not.toContain(t("save_failed"));
  expect(field().value).toBe(wrapped);
  expect(edit.current?.hasUnsavedChanges()).toBe(true);
  expect(edit.current?.deferCollapse()).toBe(false);
});

test("粘贴还在进行时收起侧栏，失败后仍是同一编辑框和未保存的文字", async () => {
  show("edit", original);
  const input = field();
  typeIn(input, wrapped);
  await act(async () => {
    shortcut("Enter");
    expect(edit.current?.deferCollapse()).toBe(true);
  });
  expect(messages()).toContain(t("copy_failed"));
  expect(field()).toBe(input);
  expect(field().value).toBe(wrapped);
  expect(edit.current?.hasUnsavedChanges()).toBe(true);
  expect(edit.current?.deferCollapse()).toBe(false);
});

test("右键仅为有换行或已截断的文本和富文本提供合并断行", () => {
  for (const content_type of ["text", "rich_text", "url", "code", "image"]) {
    for (const content of [entry.content, excerpt, wrapped, wrapped.replace("\n", "\r"), original]) {
      const candidate = { ...entry, content, content_type };
      const items = joinLinesMenu(candidate, t, () => pasteJoinedLines(candidate, { deleteAfterUse: false, moveToTop: false }));
      const show = ["text", "rich_text"].includes(content_type) && content !== excerpt && content !== original;
      expect(items.map(item => item.text)).toEqual(show ? [t("join_lines")] : []);
    }
  }
});

test("右键粘贴传入合并后的全文、原记录身份和普通粘贴选项，读取失败时停止", async () => {
  const source = entryKey(entry);
  const options = { deleteAfterUse: true, moveToTop: true };
  expect(joinedPasteRequest(excerpt + "\n\n" + wrapped, source, options)).toEqual({
    text: excerpt + "\n\n" + original, source: { id: entry.id, createdAt: entry.created_at }, ...options,
  });
  await expect(pasteJoinedLines(entry, options).catch(stoppedPasteMessage)).resolves.toBe("content_load_failed");
});
