// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import type { EntryKey } from "../../shared/lib/clipboardTypes";
import type { ClipboardEntry } from "../../shared/types";
import BatchPanel from "./BatchPanel";

const t = (key: string) => translations.en[key as TranslationKey];

test("Paste One by One submits the selected identities in their displayed order", async () => {
  const items: ClipboardEntry[] = [7, 2].map((id) => ({
    id, content_type: "text", content: String(id), preview: String(id), source_app: "Notes",
    timestamp: id + 10, created_at: id + 10, is_pinned: false,
  }));
  const container = document.createElement("div");
  const root = createRoot(container);
  const errors: unknown[] = [];
  let submitted: EntryKey[] = [];
  const render = (selection: ClipboardEntry[]) => flushSync(() => root.render(
    <BatchPanel
      t={t} items={selection} allVisibleSelected={false} canSelectAll={false} hasMore={false} deleting={false}
      onToggleSelectAll={() => {}} onDeleteSelected={() => {}} onReorder={() => {}} onRemove={() => {}}
      deleteAfterPaste={false} moveToTopAfterPaste={false} onPasteFailed={(error) => errors.push(error)}
      afterPaste={() => errors.push("Unexpected paste")} onNotice={(message) => errors.push(message)}
      onStartSequential={async (entries) => { submitted = entries; }} onClose={() => {}}
    />
  ));

  try {
    render([]);
    const sequential = container.querySelector<HTMLButtonElement>(".batch-sequential-button")!;
    expect(sequential.textContent).toBe("Paste One by One");
    expect(sequential.disabled).toBe(true);
    render(items);
    await expect.poll(() => sequential.disabled).toBe(false);
    flushSync(() => sequential.click());
    await Promise.resolve();
    expect(submitted).toEqual([{ id: 7, createdAt: 17 }, { id: 2, createdAt: 12 }]);
    expect(errors).toEqual([]);
  } finally {
    flushSync(() => root.unmount());
  }
});

test("Copy as One requires a text-only selection and keeps the panel open on failure", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const notices: string[] = [];
  let closed = false;
  const render = (kinds: string[]) => {
    const items = kinds.map((kind, index) => ({
      id: index + 1, content_type: kind, content: ["image", "video", "rich_text"].includes(kind) ? "" : kind,
      html_content: kind === "rich_text" ? '<img src="/src/assets/logo.png">' : undefined,
      preview: kind, source_app: "Notes", timestamp: index + 1, created_at: index + 1, is_pinned: false,
    }));
    flushSync(() => root.render(
      <BatchPanel
        t={t} items={items} allVisibleSelected={false} canSelectAll={false} hasMore={false} deleting={false}
        onToggleSelectAll={() => {}} onDeleteSelected={() => {}} onReorder={() => {}} onRemove={() => {}}
        deleteAfterPaste moveToTopAfterPaste onPasteFailed={(error) => { throw error; }}
        afterPaste={() => notices.push("Unexpected paste")} onNotice={(message) => notices.push(message)}
        onStartSequential={async () => {}} onClose={() => { closed = true; }}
      />
    ));
  };
  try {
    render([]);
    const copy = container.querySelector<HTMLButtonElement>(".batch-copy-button")!;
    expect(copy.disabled).toBe(true);
    for (const media of ["image", "video", "file"]) {
      render(["text"]);
      await expect.poll(() => copy.disabled).toBe(false);
      render(["text", media]);
      await expect.poll(() => copy.disabled).toBe(true);
      expect(copy.title).toBe(t("batch_copy_text_only"));
    }
    const selected = () => Array.from(container.querySelectorAll(".batch-text"), (row) => row.textContent);
    for (const kinds of [["text", "rich_text", "code", "url"], ["rich_text"]]) {
      render(kinds);
      await expect.poll(selected).toEqual(kinds);
      expect(copy.disabled).toBe(false);
      expect(copy.title).toBe("");
      // 浏览器环境没有 Tauri 命令，调用失败应保留选择。
      flushSync(() => copy.click());
      await expect.poll(() => notices.length).toBe(1);
      expect(notices.pop()).toContain(t("copy_only_failed"));
      expect(closed).toBe(false);
      await expect.poll(() => copy.disabled).toBe(false);
      expect(selected()).toEqual(kinds);
    }
  } finally {
    flushSync(() => root.unmount());
  }
});
