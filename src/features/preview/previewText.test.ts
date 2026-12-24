import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { splitMatches } from "../clipboard/searchHighlight";
import { previewText } from "./previewText";
import { selectionRequest } from "./usePreviewActions";

test.each([
  ["🧾发票🚀\n  Invoice #3\n发票", "invoice 发票", ["发票", "Invoice", "发票"]],
  ["a+b 词语\n另一行", "a+b 词 词语\n另一行", ["a+b", "词语", "另一行"]],
  ["💬发票编号：\r\n  12345", "Mail 发票 12345", ["发票", "12345"]],
  ["📎  Word\nnext", "   ", []],
] as const)("the preview applies the card's word matching to %s", (text, query, words) => {
  const { blocks, count, more } = previewText(text, query);
  expect(blocks.flat()).toEqual(splitMatches(text, query));
  expect(blocks.flat().filter(part => part.match).map(part => part.text)).toEqual(words);
  expect(count).toBe(words.length);
  expect(more).toBe(false);
});

test.each([499, 500, 501, 250_000])("keeps the full text when limiting %i matches", occurrences => {
  const text = "发票 🧾 ".repeat(occurrences);
  const { blocks, count, more } = previewText(text, "发票");
  expect(count).toBe(Math.min(500, occurrences));
  expect(more).toBe(occurrences > 500);
  expect(blocks.flat().filter(part => part.match)).toHaveLength(count);
  expect(blocks.flat().map(part => part.text).join("")).toEqual(text);
});

test("a single hit at the end of a long file survives layout boundaries and supplementary characters", () => {
  const readme = readFileSync("README.md", "utf8");
  for (const text of [readme.repeat(30), "文🧾".repeat(90_000), readme.replace(/\s+/gu, " ").repeat(30)]) {
    const original = text + " 📎发票🚀";
    const { blocks, count } = previewText(original, "发票");
    expect(count).toBe(1);
    expect(blocks.length).toBeGreaterThan(1);
    expect(blocks.flat().map(part => part.text).join("")).toBe(original);
    for (const block of blocks) {
      expect(block.map(part => part.text).join("")).not.toMatch(/[\uD800-\uDFFF]/u);
    }
  }
});

test("selection commands preserve whitespace and never identify a history record or request a paste on copy", () => {
  const text = "  🧾 发票\n\t地址  ";
  expect(selectionRequest("paste", text)).toEqual(["paste_text", { text }]);
  expect(selectionRequest("copy", text)).toEqual(["copy_to_clipboard", {
    id: 0, content: text, contentType: "text", paste: false, deleteAfterUse: false,
  }]);
});
