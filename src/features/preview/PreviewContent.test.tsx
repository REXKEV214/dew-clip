// @vitest-environment happy-dom
import { readFileSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { PreviewContent } from "./PreviewPanel";
import { usePreviewContent } from "./previewContentRequest";
import { selectedPreviewText } from "./usePreviewSelection";

const t = (key: string) => translations.zh[key as TranslationKey];
const path = "src/assets/logo.png";
const file = statSync(path);
const image = {
  id: file.ino, created_at: file.birthtimeMs, timestamp: file.mtimeMs, content_type: "image",
  content: "data:image/png;base64," + readFileSync(path).toString("base64"),
  source_app: "Git", preview: "", is_pinned: false,
};

let host: HTMLDivElement;
let root: Root;
const actions: string[][] = [];
const render = (text: string, query: string) => act(() => root.render(
  <PreviewContent t={t} entry={image} text={text} query={query}
    onSelection={(action, value) => actions.push([action, value])} />
));
const select = (range?: Range) => act(() => {
  window.getSelection()!.removeAllRanges();
  if (range) window.getSelection()!.addRange(range);
  document.dispatchEvent(new Event("selectionchange"));
});

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  window.getSelection()!.removeAllRanges();
  actions.length = 0;
  host.remove();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

test("an earlier read finishing last cannot overwrite a new document or its highlights", async () => {
  const current = readFile("README.zh-CN.md", "utf8");
  const previous = current.then(() => readFile("README.md", "utf8"));
  function Document({ read }: { read: () => Promise<string> }) {
    const text = usePreviewContent("", read);
    return <PreviewContent t={t} entry={image} text={text} query="剪贴板" onSelection={console.error} />;
  }
  act(() => root.render(<Document read={() => previous} />));
  act(() => root.render(<Document read={() => current} />));
  await act(async () => { await previous; });
  expect(host.querySelector(".preview-text")?.textContent).toBe(await current);
  expect(host.querySelector("mark[aria-current]")?.textContent).toBe("剪贴板");
});

test("late image text uses the current query and navigation is disabled for a single match", () => {
  const count = () => host.querySelector(".preview-navigation span")?.textContent;
  render("", "更新");
  expect(count()).toBeUndefined();
  const text = t("update_install_reminder");
  render(text, "DewClip.app");
  expect(count()).toBe("1/1");
  expect(host.querySelector("mark[aria-current]")?.textContent).toBe("DewClip.app");
  expect(host.querySelectorAll(".preview-navigation button:disabled")).toHaveLength(2);
  render(text, "应用程序 隐私");
  expect(count()).toBe("1/2");
  act(() => host.querySelector<HTMLButtonElement>(".preview-navigation button:last-child")!.click());
  expect(count()).toBe("2/2");
  expect(host.querySelector("mark[aria-current]")?.textContent).toBe("隐私");
  render(text, "粘贴权限");
  expect(count()).toBe("1/1");
  render(text, "不存在的词");
  expect(count()).toBeUndefined();
  expect(host.querySelector("mark")).toBeNull();
});

test("searching for i in a preview highlights the original dotted I and keeps later positions", () => {
  const text = "🧾İstanbul 发票 i";
  render(text, "i");
  expect(host.querySelector(".preview-text")?.textContent).toBe(text);
  expect(host.querySelector(".preview-navigation span")?.textContent).toBe("1/2");
  expect(host.querySelector("mark[aria-current]")?.textContent).toBe("İ");
  act(() => host.querySelector<HTMLButtonElement>(".preview-navigation button:last-child")!.click());
  expect(host.querySelector("mark[aria-current]")?.textContent).toBe("i");
});

test("the match counter distinguishes exactly 500 from a truncated count, and wraps", () => {
  render("🧾发票".repeat(500), "发票");
  const count = () => host.querySelector(".preview-navigation span")!.textContent;
  expect(count()).toBe("1/500");
  render("🧾发票".repeat(501), "发票");
  expect(count()).toBe("1/至少 500");
  act(() => host.querySelector<HTMLButtonElement>(".preview-navigation button")!.click());
  expect(count()).toBe("500/至少 500");
  expect(host.querySelectorAll("mark")).toHaveLength(500);
  act(() => host.querySelector<HTMLButtonElement>(".preview-navigation button:last-child")!.click());
  expect(count()).toBe("1/至少 500");
});

test("clips a range across the image heading, preserves highlighted whitespace, and suppresses native copy", () => {
  const text = " 🧾  发票\n\t地址  ";
  render(text, "发票 地址");
  const heading = host.querySelector("h3")!;
  const body = host.querySelector(".preview-text")!;
  const range = document.createRange();
  range.selectNodeContents(heading);
  select(range);
  expect(host.querySelector(".preview-actions")).toBeNull();
  const unhandled = new Event("copy", { bubbles: true, cancelable: true });
  heading.dispatchEvent(unhandled);
  expect(unhandled.defaultPrevented).toBe(false);
  range.setEnd(body, body.childNodes.length);
  select(range);
  expect(selectedPreviewText(body)).toBe(text);
  const copy = new Event("copy", { bubbles: true, cancelable: true });
  heading.dispatchEvent(copy);
  expect(copy.defaultPrevented).toBe(true);
  const buttons = host.querySelectorAll<HTMLButtonElement>(".preview-actions button");
  expect(buttons).toHaveLength(2);
  for (const button of buttons) {
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    button.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
    button.click();
  }
  expect(actions).toEqual([["copy", text], ["copy", text], ["paste", text]]);
  select();
  expect(host.querySelector(".preview-actions")).toBeNull();
});

test("copying across layout blocks preserves every character including original line breaks", () => {
  const text = readFileSync("README.zh-CN.md", "utf8").repeat(8);
  render(text, "DewClip");
  const body = host.querySelector(".preview-text")!;
  expect(body.querySelectorAll(".preview-block").length).toBeGreaterThan(1);
  const range = document.createRange();
  range.selectNodeContents(body);
  select(range);
  expect(selectedPreviewText(body)).toBe(text);
});

test("a search field selection owns Copy even if the document retains a preview range", () => {
  render(t("update_install_reminder"), "DewClip");
  const range = document.createRange();
  range.selectNodeContents(host.querySelector(".preview-text")!);
  select(range);
  const search = document.body.appendChild(document.createElement("input"));
  try {
    search.value = "DewClip";
    search.focus();
    search.select();
    const copy = new Event("copy", { bubbles: true, cancelable: true });
    search.dispatchEvent(copy);
    expect(copy.defaultPrevented).toBe(false);
    expect(actions).toEqual([]);
  } finally {
    search.remove();
  }
});
