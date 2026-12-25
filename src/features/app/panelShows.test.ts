// @vitest-environment happy-dom
import { expect, test } from "vitest";
import { blurPanelButtonOnShow, clearSearchAfterLongHide, createPanelShows, createSearchReset } from "./panelShows";
import { focusSearchInput } from "./SearchBox";
import { hasOpenDialog } from "./useKeyboard";

const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

test("restoring a collapsed preview resumes history without resetting the selection or focusing search", async () => {
  const resets: boolean[] = [];
  let focused = 0;
  const shows = createPanelShows((_, reset) => resets.push(reset), () => {}, () => { focused++; });
  try {
    shows.visibilityChanged(true);
    shows.hidden();
    shows.shown(true);
    await nextFrame();
    expect(resets).toEqual([false]);
    expect(focused).toBe(0);
    shows.searchRequested();
    expect(focused).toBe(1);
    shows.hidden();
    shows.shown();
    await nextFrame();
    expect(resets).toEqual([false, true]);
    expect(focused).toBe(2);
  } finally {
    shows.dispose();
  }
});

test("first visibility focuses search once and a late native show preserves the insertion point", async () => {
  const input = document.body.appendChild(document.createElement("input"));
  let focused = 0;
  const shows = createPanelShows(() => {}, () => {}, () => {
    focused++;
    focusSearchInput(input, "all");
  });
  try {
    shows.visibilityChanged(false);
    await nextFrame();
    expect(focused).toBe(0);
    shows.visibilityChanged(true);
    await nextFrame();
    expect(document.activeElement).toBe(input);
    input.setRangeText("发", 0, 0, "end");
    shows.shown();
    await nextFrame();
    input.setRangeText("票");
    expect(input.value).toBe("发票");
    expect(focused).toBe(1);
  } finally {
    shows.dispose();
    input.remove();
  }
});

test("ordinary visibility changes keep focus and hiding cancels a queued shortcut", async () => {
  const resets: boolean[] = [];
  let focused = 0;
  const shows = createPanelShows((_, reset) => resets.push(reset), () => {}, () => { focused++; });
  try {
    shows.visibilityChanged(true);
    await nextFrame();
    expect(focused).toBe(1);
    shows.visibilityChanged(false);
    shows.visibilityChanged(true);
    await nextFrame();
    expect(focused).toBe(1);
    shows.searchRequested();
    expect(focused).toBe(2);
    expect(resets).toEqual([false, false]);
    shows.visibilityChanged(false);
    shows.searchRequested();
    shows.visibilityChanged(true);
    await nextFrame();
    expect(focused).toBe(3);
    shows.visibilityChanged(false);
    shows.searchRequested();
    shows.hidden();
    shows.visibilityChanged(true);
    await nextFrame();
    expect(focused).toBe(3);
  } finally {
    shows.dispose();
  }
});

test("reopening preserves a recent search and clears it after a long absence", () => {
  const form = document.createElement("form");
  const search = form.appendChild(document.createElement("input"));
  search.value = "docker prod";
  expect(clearSearchAfterLongHide(Date.now() - 60_000, () => form.reset())).toBe(false);
  expect(search.value).toBe("docker prod");
  expect(clearSearchAfterLongHide(Date.now() - 301_000, () => form.reset())).toBe(true);
  expect(search.value).toBe("");
});

test("a pinned window keeps the search after pasting and clears it once when it closes", () => {
  const form = document.createElement("form");
  const search = form.appendChild(document.createElement("input"));
  let pinned = true;
  const reset = createSearchReset(() => pinned, () => form.reset());
  search.value = "invoice";
  reset.pasted();
  reset.pasted();
  expect(search.value).toBe("invoice");
  pinned = false;
  expect(search.value).toBe("invoice");
  reset.hidden();
  expect(search.value).toBe("");

  search.value = "receipt";
  reset.hidden();
  expect(search.value).toBe("receipt");
  reset.pasted();
  expect(search.value).toBe("");
});

test("a late WebKit hidden notification postpones the native show's reset exactly once", async () => {
  const resets: boolean[] = [];
  const shows = createPanelShows((_, reset) => resets.push(reset), () => {});
  try {
    shows.visibilityChanged(true);
    shows.hidden();
    shows.shown();
    shows.visibilityChanged(false);
    await nextFrame();
    expect(resets).toEqual([]);
    shows.visibilityChanged(true);
    await nextFrame();
    shows.shown();
    await nextFrame();
    expect(resets).toEqual([true]);
  } finally {
    shows.dispose();
  }
});

test("a native show waits for page visibility and one frame before resetting", async () => {
  const resets: AbortSignal[] = [];
  const shows = createPanelShows((show, reset) => { if (reset) resets.push(show); }, () => {});
  try {
    shows.shown();
    shows.visibilityChanged(false);
    await nextFrame();
    expect(resets).toHaveLength(0);
    shows.visibilityChanged(true);
    expect(resets).toHaveLength(0);
    await nextFrame();
    expect(resets).toHaveLength(1);
    shows.shown();
    await nextFrame();
    expect(resets).toHaveLength(1);
  } finally {
    shows.dispose();
  }
});

test("rapid re-hide cancels a queued reset and aborts viewport work from an earlier show", async () => {
  const resets: AbortSignal[] = [];
  const shows = createPanelShows((show, reset) => { if (reset) resets.push(show); }, () => {});
  try {
    shows.visibilityChanged(true);
    shows.shown();
    shows.hidden();
    await nextFrame();
    expect(resets).toHaveLength(0);

    shows.shown();
    await nextFrame();
    expect(resets).toHaveLength(1);
    shows.visibilityChanged(false);
    expect(resets[0].aborted).toBe(true);

    shows.hidden();
    shows.shown();
    await nextFrame();
    expect(resets).toHaveLength(1);
    shows.visibilityChanged(true);
    await nextFrame();
    expect(resets).toHaveLength(2);
    expect(resets[1].aborted).toBe(false);
  } finally {
    shows.dispose();
  }
});

test("an initially visible document and its late native shown event use the same show", async () => {
  const resumes: { show: AbortSignal; reset: boolean }[] = [];
  const shows = createPanelShows((show, reset) => resumes.push({ show, reset }), () => {});
  try {
    shows.visibilityChanged(true);
    await nextFrame();
    expect(resumes.map(({ reset }) => reset)).toEqual([false]);
    shows.shown();
    await nextFrame();
    expect(resumes.map(({ reset }) => reset)).toEqual([false, true]);
    expect(resumes[1].show).toBe(resumes[0].show);
  } finally {
    shows.dispose();
  }
});

test("showing the panel preserves the search input and the focused dialog button", () => {
  const section = document.createElement("section");
  section.innerHTML = '<input type="search" value="search text"><button>Close</button>';
  const search = section.querySelector("input")!;
  const button = section.querySelector("button")!;
  document.body.append(section);
  try {
    search.focus();
    blurPanelButtonOnShow(hasOpenDialog());
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("search text");

    section.setAttribute("aria-modal", "true");
    button.focus();
    blurPanelButtonOnShow(hasOpenDialog());
    expect(document.activeElement).toBe(button);

    section.removeAttribute("aria-modal");
    blurPanelButtonOnShow(hasOpenDialog());
    expect(document.activeElement).not.toBe(button);
  } finally {
    section.remove();
  }
});
