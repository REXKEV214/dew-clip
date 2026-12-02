// @vitest-environment happy-dom
import { expect, test } from "vitest";
import { createPanelShows } from "../app/panelShows";
import { cardInHistoryViewport, historyListPadding, historyViewport, nudgeHistoryPaint, recoverBlankHistory,
  resetHistoryScroll, watchHistoryViewport } from "./historyViewport";

const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

test("the repaint runs for one frame on each show and ignores a retry on the same show", async () => {
  const scroller = document.createElement("div");
  const visibleShows: AbortSignal[] = [];
  const shows = createPanelShows((show, reset) => {
    if (!reset) return;
    visibleShows.push(show);
    nudgeHistoryPaint(scroller, show);
  }, () => {});
  try {
    shows.shown();
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(false);

    shows.visibilityChanged(true);
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(true);
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(false);
    nudgeHistoryPaint(scroller, visibleShows[0]);
    expect(scroller.classList.contains("is-repainting")).toBe(false);

    shows.hidden();
    shows.shown();
    await nextFrame();
    expect(visibleShows).toHaveLength(2);
    expect(scroller.classList.contains("is-repainting")).toBe(true);
  } finally {
    shows.dispose();
  }
});

test("re-hide cancels the scheduled repaint cleanup and restores the scroller immediately", async () => {
  const scroller = document.createElement("div");
  const shows = createPanelShows((show, reset) => {
    if (reset) nudgeHistoryPaint(scroller, show);
  }, () => {});
  try {
    shows.visibilityChanged(true);
    shows.shown();
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(true);
    shows.hidden();
    expect(scroller.classList.contains("is-repainting")).toBe(false);

    shows.shown();
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(true);
    await nextFrame();
    expect(scroller.classList.contains("is-repainting")).toBe(false);
  } finally {
    shows.dispose();
  }
});

test("resyncs a Virtuoso list that is already at the top but still has leading padding", () => {
  const scroller = document.createElement("div");
  const list = document.createElement("div");
  list.dataset.testid = "virtuoso-item-list";
  list.style.paddingTop = "230px";
  scroller.append(list);
  document.body.append(scroller);
  let scrollEvents = 0;
  scroller.addEventListener("scroll", () => scrollEvents++);
  try {
    expect(historyListPadding(scroller)).toBe("230px");
    expect(resetHistoryScroll(scroller, () => { throw new Error("Already at the top"); })).toBe(true);
    expect(scrollEvents).toBe(1);

    list.style.paddingTop = "0px";
    expect(resetHistoryScroll(scroller, () => { throw new Error("Already at the top"); })).toBe(false);
    expect(scrollEvents).toBe(1);
  } finally {
    scroller.remove();
  }
});

test("a scrolled-away list goes to the top before it is checked", () => {
  const scroller = document.createElement("div");
  scroller.scrollTop = 230;
  expect(resetHistoryScroll(scroller, () => scroller.scrollTo(0, 0))).toBe(true);
  expect(scroller.scrollTop).toBe(0);
});

test("the probe's viewport test counts actual intersections, including partially visible cards", () => {
  const viewport = new DOMRect(0, 120, 352, 400);
  expect(cardInHistoryViewport(new DOMRect(8, 500, 336, 80), viewport)).toBe(true);
  expect(cardInHistoryViewport(new DOMRect(8, 520, 336, 80), viewport)).toBe(false);
  expect(cardInHistoryViewport(new DOMRect(8, 150, 336, 0), viewport)).toBe(false);
  expect(cardInHistoryViewport(new DOMRect(352, 150, 336, 50), viewport)).toBe(false);
});

test("a zero-height viewport stays pending until hide cancels it", async () => {
  const scroller = document.createElement("div");
  const show = new AbortController();
  let remounts = 0;
  document.body.append(scroller);
  try {
    expect(historyViewport(scroller)).toBeNull();
    watchHistoryViewport(scroller, show.signal, () => { throw new Error("No layout yet"); }, () => remounts++);
    await nextFrame();
    show.abort();
    await nextFrame();
    expect(remounts).toBe(0);
  } finally {
    show.abort();
    scroller.remove();
  }
});

test("a settled blank viewport remounts at most once, and a cancelled show cannot remount", () => {
  const blank = new AbortController();
  const healthy = new AbortController();
  const hidden = new AbortController();
  let remounts = 0;
  const remount = () => remounts++;
  recoverBlankHistory(blank.signal, 0, remount);
  recoverBlankHistory(blank.signal, 0, remount);
  recoverBlankHistory(healthy.signal, 1, remount);
  recoverBlankHistory(healthy.signal, 0, remount);
  hidden.abort();
  recoverBlankHistory(hidden.signal, 0, remount);
  expect(remounts).toBe(1);
  recoverBlankHistory(new AbortController().signal, 0, remount);
  expect(remounts).toBe(2);
});
