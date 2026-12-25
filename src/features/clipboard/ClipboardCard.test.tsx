// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import type { ClipboardEntry } from "../../shared/types";
import { ignoreAppAction } from "../app/useCardContextMenu";
import ClipboardCard from "./ClipboardCard";
import { setClockVisible } from "./useNow";

test("text excerpts preserve newlines, change with the term and never replace the entry used for paste", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const entry: ClipboardEntry = {
    id: 1, content_type: "rich_text", content: "第一段", preview: "会议摘要", source_app: "Safari",
    timestamp: Date.now(), is_pinned: false, matched_copy: { source_app: "备忘录", copied_at: Date.now() },
  };
  const pasted: ClipboardEntry[] = [];
  const paste = (item: ClipboardEntry) => pasted.push(item);
  const show = (searchTerm: string, text?: string) => act(() => root.render(
    <ClipboardCard item={{ ...entry, match_excerpt: text ? { source: "content", text } : undefined }}
      t={(key) => translations.zh[key as TranslationKey]} selected={false} batchMode={false} batchChecked={false}
      searchTerm={searchTerm} onPaste={paste} onToggleBatch={paste} onContextMenu={paste}
      onEdit={paste} onTogglePin={paste} onDelete={paste} onPasteAsText={paste} />
  ));
  try {
    show("发票", "…最后确认\n发票已寄出…");
    expect(host.querySelector(".card-text")?.textContent).toBe("…最后确认\n发票已寄出…");
    expect(host.querySelector(".card-text mark")?.textContent).toBe("发票");
    expect(host.querySelector(".card-app-name")?.textContent).toBe("备忘录");
    host.querySelector<HTMLElement>(".card")!.click();
    expect(pasted[0].content).toBe("第一段");
    show("财务", "…交给财务");
    expect(host.querySelector(".card-text mark")?.textContent).toBe("财务");
    show("会议");
    expect(host.querySelector(".card-text")?.textContent).toBe("会议摘要");
    show("第一段");
    expect(host.querySelector(".card-text mark")?.textContent).toBe("第一段");
  } finally {
    act(() => root.unmount());
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});

test("image excerpts put a highlighted single line under the thumbnail only for an OCR match", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const entry: ClipboardEntry = {
    id: 2, content_type: "image", content: "image.png", preview: "图片", source_app: "预览",
    timestamp: Date.now(), is_pinned: false, ocr_match: true,
    match_excerpt: { source: "ocr", text: "订单号 20261225\r\n发票\n已寄出" },
  };
  const actions: ClipboardEntry[] = [];
  const select = (item: ClipboardEntry) => actions.push(item);
  const show = (item: ClipboardEntry, searchTerm: string, locale: "zh" | "en") => act(() => root.render(
    <ClipboardCard item={item} t={(key) => translations[locale][key as TranslationKey]} selected={false}
      batchMode={false} batchChecked={false} searchTerm={searchTerm} onPaste={select} onToggleBatch={select}
      onContextMenu={select} onEdit={select} onTogglePin={select} onDelete={select} onPasteAsText={select} />
  ));
  try {
    show(entry, "发票 预览", "zh");
    expect(host.querySelector(".card-image-frame + .card-ocr")?.textContent).toBe("图中文字：订单号 20261225 发票 已寄出");
    expect(host.querySelector(".card-ocr mark")?.textContent).toBe("发票");
    expect(host.querySelector(".card-image")?.getAttribute("src")).toBe(entry.content);
    show(entry, "发票", "en");
    expect(host.querySelector(".card-ocr")?.textContent).toMatch(/^Text in image: /);
    for (const [prefix, expected] of [
      ["…已开具的订单号 20261225 ", "…订单号 20261225 "],
      ["收件人：李明和王阳的公司名称", "…和王阳的公司名称"],
      ["…客户 123456789012345", "…123456789012345"],
      ["…客户 👩‍💻12345678901234", "…👩‍💻12345678901234"],
      ["…客户 👩‍💻123456789012345", "…123456789012345"],
      ["…客户 e\u0301123456789012345", "…e\u0301123456789012345"],
    ]) {
      show({ ...entry, match_excerpt: { source: "ocr", text: prefix + "发票已寄出" } }, "发票", "zh");
      expect(host.querySelector(".card-ocr-text")?.textContent).toBe(expected + "发票已寄出");
      expect(host.querySelector(".card-ocr mark")?.textContent).toBe("发票");
    }
    show({ ...entry, match_excerpt: undefined }, "发票", "zh");
    expect(host.querySelector(".card-ocr")).toBeNull();
    show(entry, "", "zh");
    expect(host.querySelector(".card-ocr")).toBeNull();
  } finally {
    act(() => root.unmount());
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});

test("the ignore action follows the displayed copy without borrowing another application's path", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const now = Date.now();
  const entry: ClipboardEntry = {
    id: 7, content_type: "text", content: "Notes", preview: "Notes", source_app: "Safari",
    source_app_path: "/Applications/Safari.app", timestamp: now, created_at: now - 86_400_000, is_pinned: false,
    matched_copy: { source_app: "微信", source_app_path: null, copied_at: now - 7_500_000 },
  };
  const t = (key: string) => translations.zh[key as TranslationKey];
  const ignored: string[][] = [];
  const menu: ClipboardEntry[] = [];
  const select = (item: ClipboardEntry) => menu.push(item);
  const ignore = () => {
    host.querySelector(".card")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    return ignoreAppAction(menu[menu.length - 1], t, (name, path) => ignored.push([name, path]));
  };
  const show = (item: ClipboardEntry) => act(() => root.render(
    <ClipboardCard item={item} t={t} selected batchMode={false}
      batchChecked={false} searchTerm="Notes" onPaste={select} onToggleBatch={select} onContextMenu={select}
      onEdit={select} onTogglePin={select} onDelete={select} onPasteAsText={select} />
  ));
  try {
    show(entry);
    expect(host.querySelector(".card-app-name")?.textContent).toBe("微信");
    expect(host.querySelector("time")?.textContent).toBe("2 h");
    const unavailable = ignore();
    expect(menu[0]).toBe(entry);
    expect(menu[0].source_app_path).toBe("/Applications/Safari.app");
    expect(menu[0].timestamp).toBe(now);
    expect(unavailable.enabled).toBe(false);
    expect(unavailable.action).toBeUndefined();
    show({ ...entry, matched_copy: { ...entry.matched_copy!, source_app_path: "/Applications/WeChat.app" } });
    expect(host.querySelector(".card-app-name")?.textContent).toBe("微信");
    ignore().action!();
    expect(ignored).toEqual([["微信", "/Applications/WeChat.app"]]);
    show({ ...entry, matched_copy: undefined });
    expect(host.querySelector(".card-app-name")?.textContent).toBe("Safari");
    ignore().action!();
    expect(ignored[1]).toEqual(["Safari", "/Applications/Safari.app"]);
    show({ ...entry, matched_copy: { source_app: "微信", copied_at: null } });
    expect(host.querySelector("time")?.textContent).toBe("1 d");
    show({ ...entry, matched_copy: { source_app: "", copied_at: entry.created_at! } });
    expect(host.querySelector(".card-app-name")?.textContent).toBe("未知来源");
    expect(host.querySelector("time")?.textContent).toBe("1 d");
  } finally {
    act(() => root.unmount());
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});

test("selection renders only the changed cards and a clock tick updates only their labels", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const changesAt = Date.now() + 500;
  const rows: ClipboardEntry[] = [1, 2, 3].map((id) => ({
    id, content_type: "text", content: `Note ${id}`, source_app: "Notes",
    timestamp: changesAt - 60_000, preview: "", is_pinned: false,
  }));
  const renders = [0, 0, 0];
  // Rendering the Delete button reads its translated title and accessible name.
  const translators = rows.map((_, index) => (key: string) => {
    if (key === "delete") renders[index] += 0.5;
    return translations.en[key as TranslationKey];
  });
  const noAction = () => {};
  const select = (id: number) => act(() => root.render(rows.map((item, index) => (
    <ClipboardCard key={item.id} item={item} t={translators[index]} selected={item.id === id}
      batchMode={false} batchChecked={false} searchTerm="" onPaste={noAction} onToggleBatch={noAction}
      onContextMenu={noAction} onEdit={noAction} onTogglePin={noAction} onDelete={noAction}
      onPasteAsText={noAction} />
  ))));
  const labels = () => [...host.querySelectorAll("time")].map((label) => label.textContent);
  try {
    select(1);
    expect(labels()).toEqual(["< 1 min", "< 1 min", "< 1 min"]);
    expect(renders).toEqual([1, 1, 1]);
    select(2);
    expect(host.querySelector(".card.is-selected")?.id).toBe("clipboard-item-2");
    expect(renders).toEqual([2, 2, 1]);

    act(() => setClockVisible(false));
    await new Promise((resolve) => setTimeout(resolve, Math.max(0, changesAt - Date.now()) + 10));
    act(() => setClockVisible(true));
    expect(labels()).toEqual(["1 min", "1 min", "1 min"]);
    expect(renders).toEqual([2, 2, 1]);
  } finally {
    act(() => root.unmount());
    setClockVisible(true);
    host.remove();
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});
