// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import type { ClipboardEntry } from "../../shared/types";
import ClipboardCard from "./ClipboardCard";
import { setClockVisible } from "./useNow";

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
