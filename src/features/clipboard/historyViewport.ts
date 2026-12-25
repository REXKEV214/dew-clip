type Bounds = Pick<DOMRectReadOnly, "top" | "right" | "bottom" | "left">;
const verifiedShows = new WeakSet<AbortSignal>();
const repaintedShows = new WeakSet<AbortSignal>();

export function historyViewport(scroller: HTMLElement): Bounds | null {
  if (scroller.clientHeight === 0) return null;
  const rect = scroller.getBoundingClientRect();
  const top = Math.max(rect.top, 0);
  const right = Math.min(rect.right, window.innerWidth);
  const bottom = Math.min(rect.bottom, window.innerHeight);
  const left = Math.max(rect.left, 0);
  return right > left && bottom > top ? { top, right, bottom, left } : null;
}

export function cardInHistoryViewport(card: Bounds, viewport: Bounds): boolean {
  return Math.min(card.right, viewport.right) > Math.max(card.left, viewport.left) &&
    Math.min(card.bottom, viewport.bottom) > Math.max(card.top, viewport.top);
}

export function countCardsInHistoryViewport(scroller: HTMLElement, viewport: Bounds) {
  let count = 0;
  for (const card of scroller.querySelectorAll(".card, .search-favorite")) {
    if (cardInHistoryViewport(card.getBoundingClientRect(), viewport)) count++;
  }
  return count;
}

export const historyListPadding = (scroller: HTMLElement) => {
  const list = scroller.querySelector("[data-history-list]");
  return list ? getComputedStyle(list).paddingTop : null;
};

/** Give WebKit one visible frame with a fresh layer for the scroll contents. */
export function nudgeHistoryPaint(scroller: HTMLElement, show: AbortSignal) {
  if (show.aborted || repaintedShows.has(show)) return;
  repaintedShows.add(show);
  scroller.classList.add("is-repainting");

  const restore = () => {
    cancelAnimationFrame(frame);
    scroller.classList.remove("is-repainting");
    show.removeEventListener("abort", restore);
  };
  const frame = requestAnimationFrame(restore);
  show.addEventListener("abort", restore, { once: true });
}

/** At zero, scrollTo would not cause a scroll event for Virtuoso to read. */
export function resetHistoryScroll(scroller: HTMLElement, scrollToTop: () => void) {
  if (scroller.scrollTop !== 0) {
    scrollToTop();
    return true;
  }
  if (Number.parseFloat(historyListPadding(scroller) ?? "") > 0) {
    scroller.dispatchEvent(new Event("scroll"));
    return true;
  }
  return false;
}

export function recoverBlankHistory(show: AbortSignal, cardsInViewport: number, remount: () => void) {
  if (show.aborted || verifiedShows.has(show)) return;
  verifiedShows.add(show);
  if (cardsInViewport === 0) remount();
}

/** Wait for geometry without polling frames while the viewport has no size. */
export function watchHistoryViewport(
  scroller: HTMLElement,
  show: AbortSignal,
  resetScroll: () => boolean,
  remount: () => void,
) {
  if (show.aborted || verifiedShows.has(show)) return;
  let frame: number | null = null;
  let stopped = false;
  const stop = () => {
    stopped = true;
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    observer.disconnect();
    show.removeEventListener("abort", stop);
  };
  const schedule = () => {
    if (stopped || show.aborted || frame !== null) return;
    frame = requestAnimationFrame(() => {
      frame = null;
      if (stopped || show.aborted || verifiedShows.has(show) || document.visibilityState !== "visible") return;
      const viewport = historyViewport(scroller);
      if (!viewport) return;
      if (resetScroll()) {
        schedule();
        return;
      }
      stop();
      recoverBlankHistory(show, countCardsInHistoryViewport(scroller, viewport), remount);
    });
  };
  const observer = new ResizeObserver(schedule);
  show.addEventListener("abort", stop, { once: true });
  observer.observe(scroller);
  schedule();
  return stop;
}
