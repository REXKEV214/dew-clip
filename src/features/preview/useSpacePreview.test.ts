import { describe, expect, it } from "vitest";
import type { ClipboardEntry } from "../../shared/types";
import { canPreview, entryIdFromCard, panelAfterPreview } from "./useSpacePreview";

const entry = (content_type: string) => ({ content_type }) as ClipboardEntry;

describe("space preview", () => {
  it("previews media, text and file lists with paths", () => {
    for (const type of ["text", "rich_text", "code", "url", "image", "video"]) {
      expect(canPreview(entry(type))).toBe(true);
    }
    expect(canPreview({ ...entry("file"), content: "" })).toBe(false);
    expect(canPreview({ ...entry("file"), content: "/tmp/a\n/tmp/b" })).toBe(true);
  });

  it("reads the entry id from a card", () => {
    expect(entryIdFromCard("clipboard-item-42")).toBe(42);
    expect(entryIdFromCard("clipboard-item-")).toBeNull();
    expect(entryIdFromCard("clipboard-item-x")).toBeNull();
    expect(entryIdFromCard("something-else")).toBeNull();
    expect(entryIdFromCard(undefined)).toBeNull();
  });

  it("returns to favorites or an active queue when Space is released", () => {
    expect(panelAfterPreview("favorites", false)).toBe("favorites");
    expect(panelAfterPreview("queue", true)).toBe("queue");
    expect(panelAfterPreview("queue", false)).toBeNull();
    expect(panelAfterPreview(null, true)).toBeNull();
  });
});
