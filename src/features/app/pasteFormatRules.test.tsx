// @vitest-environment happy-dom
import { useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { PasteFormatRuleList } from "../settings/components/groups/PasteFormatRules";
import { getPasteFormatMenuItems, pasteFormatMenuItems, type PasteFormatRule } from "./pasteFormatRules";
import type { PasteFormat } from "./usePasteActions";

const zh = (key: string) => translations.zh[key as TranslationKey];
const en = (key: string) => translations.en[key as TranslationKey];
const notes = { name: "备忘录", path: "/System/Applications/Notes.app", bundleId: "com.apple.Notes" };

test("the checked choice cancels the displayed app’s rule and the other choices replace it", () => {
  const choices = new Map<string, PasteFormat | null>();
  const formats: PasteFormat[] = ["original", "plain", "markdown"];
  for (const current of [null, ...formats]) {
    const menu = pasteFormatMenuItems({ ...notes, format: current }, zh, (app, format) => choices.set(app.bundleId, format));
    expect(menu[0]).toEqual({ separator: true });
    expect(menu[1]).toEqual({ text: "往「备忘录」粘贴时总是用", enabled: false });
    const items = menu.slice(2);
    expect(items.map((item) => item.text)).toEqual(["原格式", "纯文本", "Markdown 文本"]);
    expect(items.map((item) => item.checked)).toEqual(formats.map((format) => current === format));
    items.forEach((item, index) => {
      choices.clear();
      item.action!();
      expect([...choices]).toEqual([[notes.bundleId, current === formats[index] ? null : formats[index]]]);
    });
  }
});

test("a long app name is shortened only in the caption", () => {
  const names = new Set<string>();
  const name = "Notes $& " + "📋".repeat(24);
  const menu = pasteFormatMenuItems({ ...notes, name, format: null }, en, (app) => names.add(app.name));
  expect(menu[1].text).toBe("Always paste into Notes $& " + "📋".repeat(14) + "… as");
  menu[2].action!();
  expect([...names]).toEqual([name]);
});

test("no identifier or a failed target lookup leaves the regular paste choices available", async () => {
  const messages: string[] = [];
  expect(pasteFormatMenuItems(null, en, (app) => messages.push(app.name))).toEqual([]);
  expect(pasteFormatMenuItems({ ...notes, bundleId: "", format: null }, en, (app) => messages.push(app.name))).toEqual([]);
  // 浏览器没有 Tauri，实际调用 get_paste_target 会失败。
  const extra = await getPasteFormatMenuItems(en, (message) => messages.push(message));
  expect(extra).toEqual([]);
  expect(messages).toEqual([]);
});

test("settings show the app, format and remove button and hide the row after removing the last rule", () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  function Settings() {
    const [rules, setRules] = useState<PasteFormatRule[]>([
      { ...notes, format: "plain" },
      { bundleId: "com.apple.TextEdit", name: "文本编辑", path: "/System/Applications/TextEdit.app", format: "markdown" },
    ]);
    return <PasteFormatRuleList rules={rules} t={zh} onRemove={(target) => {
      setRules((current) => current.filter((rule) => rule.bundleId !== target.bundleId));
    }} />;
  }
  try {
    flushSync(() => root.render(<Settings />));
    expect([...host.querySelectorAll("li")].map((item) => item.textContent)).toEqual(["备忘录纯文本", "文本编辑Markdown 文本"]);
    expect(host.querySelector("[title]")?.getAttribute("title")).toBe(notes.path);
    flushSync(() => host.querySelector<HTMLButtonElement>('[aria-label="移除「文本编辑」的粘贴格式"]')!.click());
    expect(host.querySelector("li")?.textContent).toBe("备忘录纯文本");
    flushSync(() => host.querySelector<HTMLButtonElement>('[aria-label="移除「备忘录」的粘贴格式"]')!.click());
    expect(host.querySelector(".setting-row")).toBeNull();
  } finally {
    root.unmount();
    host.remove();
  }
});
