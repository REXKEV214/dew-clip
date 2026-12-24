import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { linePasteMenuItems } from "./linePasteMenu";

const menu = (content: string, kind = "text", active = false) => linePasteMenuItems({
  id: 1, content_type: kind, content, preview: content, source_app: "Notes", timestamp: 1, is_pinned: false,
}, active, (key) => translations.zh[key as TranslationKey], (error) => { throw error; });

test("offers nonempty lines from text entries with the current queue action", () => {
  for (const kind of ["text", "rich_text", "code", "url"]) {
    expect(menu(" \t\r\n姓名\r\n \n", kind)).toHaveLength(0);
    expect(menu("姓名\r地址", kind)[0].text).toBe("逐行粘贴");
    expect(menu("姓名\r\n\t\n地址", kind, true)[0].text).toBe("逐行加入顺序粘贴队列");
  }
  for (const kind of ["image", "file", "video"]) expect(menu("姓名\n地址", kind)).toHaveLength(0);
});

test("a truncated list entry leaves the full line count to the backend", () => {
  const firstLine = "😀".repeat(2000);
  expect(menu(firstLine)).toHaveLength(0);
  expect(menu(firstLine + "... [Truncated for speed]")).toHaveLength(1);
  expect(menu("short... [Truncated for speed]")).toHaveLength(0);
});
