import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TYPE_FILTERS } from "../../shared/lib/clipboardTypes";
import { cardInHistoryViewport, countCardsInHistoryViewport, historyListPadding, historyViewport } from "./historyViewport";

type Scenario = "top" | "middle" | "empty" | "idle" | "long" | "rapid" | "silent";
type Status = { log: string; automatic: { scenario: Scenario; cycles: number } | null;
  processStartedMs: number | null; lastShownMs: number; startKind: "cold" | "warm" | null };
const delayedSamples = [50, 250];
const sleep = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));

const listArea = () => document.querySelector<HTMLElement>(".list-area");
const scroller = () => listArea()?.querySelector<HTMLElement>(".clipboard-list");
const tabs = () => document.querySelectorAll<HTMLButtonElement>(".type-tabs [role='tab']");

function measure() {
  const area = listArea();
  const scroll = scroller();
  const viewport = scroll?.getBoundingClientRect();
  const cards = Array.from(area?.querySelectorAll<HTMLElement>(".card") ?? []);
  const rect = (element: Element) => {
    const { x, y, width, height } = element.getBoundingClientRect();
    return { x, y, width, height };
  };
  const readyViewport = scroll ? historyViewport(scroll) : null;
  const center = viewport && viewport.width > 0 && viewport.height > 0
    ? document.elementFromPoint(viewport.x + viewport.width / 2, viewport.y + viewport.height / 2)
    : null;
  const inViewport = scroll && readyViewport ? countCardsInHistoryViewport(scroll, readyViewport) : 0;
  return {
    visibilityState: document.visibilityState,
    items: area?.dataset.historyItems === undefined ? null : Number(area.dataset.historyItems),
    queryReady: area?.dataset.historyReady === "true",
    emptyState: Boolean(area?.querySelector(".empty-state")),
    scroller: scroll ? {
      ...rect(scroll),
      clientHeight: scroll.clientHeight,
      scrollTop: scroll.scrollTop,
      scrollHeight: scroll.scrollHeight,
    } : null,
    paddingTop: scroll ? historyListPadding(scroll) : null,
    cards: cards.length,
    inViewport,
    firstCards: cards.slice(0, 3).map(rect),
    centerHit: center ? { tag: center.tagName, className: center.getAttribute("class"),
      inCard: Boolean(center.closest(".card")) } : null,
  };
}

const record = (sample: object) => invoke<void>("debug_history_sample", { sample });

export function soakSkipReason(result: Pick<ReturnType<typeof measure>, "visibilityState" | "queryReady" | "items"> | null) {
  if (!result) return "no-sample";
  if (result.visibilityState !== "visible") return "page-hidden";
  if (!result.queryReady) return "query-pending";
  if (result.items === null) return "list-unavailable";
  return result.items === 0 ? "empty-list" : null;
}

function firstScreen() {
  const scroll = scroller();
  const viewport = scroll && historyViewport(scroll);
  if (!viewport || listArea()?.dataset.historyReady !== "true") return null;
  const cards = Array.from(scroll.querySelectorAll<HTMLElement>(".card"))
    .filter(card => cardInHistoryViewport(card.getBoundingClientRect(), viewport));
  if (!cards.length) return null;
  const geometry = [];
  for (const card of cards) {
    const frame = card.querySelector(".card-image-frame");
    if (!frame) continue;
    const image = frame.querySelector("img");
    if (!image?.complete || !image.naturalWidth) return { sizes: null, images: null };
    const { width, height } = image.getBoundingClientRect();
    if (width <= 0 || height <= 0) return { sizes: null, images: null };
    geometry.push([card.id, width, height]);
  }
  return { sizes: JSON.stringify(geometry), images: geometry.length };
}

export function stableImageSizes() {
  let sizes: string | null = null;
  let frames = 0;
  return (next: string | null) => {
    frames = next === null ? 0 : next === sizes ? frames + 1 : 1;
    sizes = next;
    return frames === 3;
  };
}

async function waitFor(condition: () => boolean, message: string) {
  const deadline = performance.now() + 5000;
  while (!condition()) {
    if (performance.now() >= deadline) throw new Error(message);
    await sleep(25);
  }
}

async function prepare(scenario: Scenario) {
  if (scenario === "silent") return;
  await waitFor(() => !document.hidden && listArea()?.dataset.historyReady === "true",
    "Show the history list and wait for the current query");
  const selected = document.querySelector<HTMLButtonElement>(".type-tabs [aria-selected='true']");
  selected?.click();
  await waitFor(() => listArea()?.dataset.historyReady === "true" &&
    Number(listArea()?.dataset.historyItems) > 0,
  "Seed the isolated database and clear the search field before soaking");
  if (scenario === "empty") {
    const video = tabs()[TYPE_FILTERS.indexOf("video")];
    if (!video) throw new Error("The video tab is unavailable");
    video.click();
    await waitFor(() => listArea()?.dataset.historyReady === "true" &&
      Boolean(listArea()?.querySelector(".empty-state")), "The video tab must be empty");
    return;
  }
  await waitFor(() => (scroller()?.clientHeight ?? 0) > 0, "The history viewport is unavailable");
  const scroll = scroller();
  if (!scroll) throw new Error("History scroller is unavailable");
  if (scenario === "middle") {
    await waitFor(() => scroll.scrollHeight > 3 * scroll.clientHeight, "The history list is too short");
    scroll.scrollTop = (scroll.scrollHeight - scroll.clientHeight) / 2;
    await waitFor(() => scroll.scrollTop > 0 &&
      Number(scroller()?.querySelector("[data-item-index]")?.getAttribute("data-item-index")) > 0,
    "The virtual list did not scroll away from the first card");
  } else if (scenario === "top") {
    scroll.scrollTop = 0;
  }
}

export async function startHistoryDiagnostics() {
  // 首屏可能早于 IPC 就绪。先记录可见帧，再按原生显示时间归属。
  const earlyFrames: { at: number; screen: ReturnType<typeof firstScreen> }[] = [];
  let bootFrame = 0;
  const captureBootFrame = () => {
    earlyFrames.push({ at: performance.timeOrigin + performance.now(), screen: document.hidden ? null : firstScreen() });
    if (earlyFrames.length < 600) bootFrame = requestAnimationFrame(captureBootFrame);
  };
  bootFrame = requestAnimationFrame(captureBootFrame);
  const status = await invoke<Status | null>("debug_history_status").catch(error => {
    cancelAnimationFrame(bootFrame);
    throw error;
  });
  if (!status) { cancelAnimationFrame(bootFrame); return; }

  let showNumber = 0;
  let shownAt: number | null = null;
  let frame = 0;
  let lastNativeShow = 0;
  let nativeEvents = 0;
  let firstCardSeen = false;
  let timers: number[] = [];
  let run: { scenario: Scenario; iteration: number } | null = null;
  let lastSample: { show: number; measurement: ReturnType<typeof measure> } | null = null;
  const sample = (when: string) => {
    const now = performance.now();
    const measurement = measure();
    if (when === "250ms" || (run?.scenario === "rapid" && when === "50ms")) {
      lastSample = { show: showNumber, measurement };
    }
    void record({
      kind: "sample", when, show: showNumber, run, pageMs: now,
      sinceShownMs: shownAt === null ? null : now - shownAt,
      ...measurement,
    }).catch(console.error);
  };
  const clear = () => {
    timers.forEach((timer) => window.clearTimeout(timer));
    timers = [];
  };
  const shown = (at: number) => {
    if (at <= lastNativeShow) return;
    lastNativeShow = at;
    clear();
    cancelAnimationFrame(frame);
    showNumber++;
    shownAt = at - performance.timeOrigin;
    sample("0ms");
    timers = delayedSamples.map((ms) => window.setTimeout(() => sample(`${ms}ms`), ms));
    let sawCard = false;
    const stable = stableImageSizes();
    const timing = (phase: string, now: number, images?: number | null) => {
      void record({ kind: "timing", phase, show: showNumber, startKind: status.startKind,
        processMs: status.processStartedMs === null ? null : now - status.processStartedMs,
        showMs: now - at, images }).catch(console.error);
    };
    const observeScreen = (now: number, screen: ReturnType<typeof firstScreen>) => {
      if (screen && !sawCard) {
        if (!firstCardSeen && status.processStartedMs !== null) timing("process-to-first-visible-card", now);
        firstCardSeen = true;
        sawCard = true;
        timing("show-to-first-visible-card", now);
      }
      if (stable(screen?.sizes ?? null)) {
        timing("first-screen-image-sizes-stable", now, screen?.images);
        return true;
      }
      return false;
    };
    cancelAnimationFrame(bootFrame);
    for (const sample of earlyFrames.splice(0)) {
      if (sample.at >= at && observeScreen(sample.at, sample.screen)) return;
    }
    const observe = () => {
      const now = performance.timeOrigin + performance.now();
      if (observeScreen(now, document.hidden ? null : firstScreen())) return;
      if (now - at < 10_000) frame = requestAnimationFrame(observe);
      else timing("visible-frame-timeout", now);
    };
    frame = requestAnimationFrame(observe);
  };
  const onVisibilityChange = () => {
    if (!document.hidden) sample("visible");
    else clear();
  };
  document.addEventListener("visibilitychange", onVisibilityChange);
  window.addEventListener("history-list-remount", () => sample("remount"));
  await Promise.all([
    listen("clipboard-hidden", () => { nativeEvents++; clear(); cancelAnimationFrame(frame); shownAt = null; }),
    listen<number>("debug-history-shown", ({ payload }) => { nativeEvents++; shown(payload); }),
  ]);
  // The native panel may already have been shown while the WebView was starting.
  const beforeStatus = nativeEvents;
  const initial = await invoke<Status>("debug_history_status");
  if (nativeEvents === beforeStatus && initial.lastShownMs) shown(initial.lastShownMs);
  cancelAnimationFrame(bootFrame);
  earlyFrames.length = 0;
  sample("probe-ready");

  let running = false;
  let stopRequested = false;
  async function soak(scenario: Scenario, cycles = scenario === "silent" ? 1 : 50) {
    if (running) throw new Error("A history soak is already running");
    if (!Number.isInteger(cycles) || cycles < 1 || cycles > 500 || (scenario === "silent" && cycles !== 1)) {
      throw new Error("Choose 1–500 cycles, or 1 for a silent launch");
    }
    running = true;
    stopRequested = false;
    const summary = { scenario, attempted: 0, evaluated: 0, skipped: 0, skipReasons: {} as Record<string, number>,
      noDomCards: 0, cardsOutsideViewport: 0, zeroViewport: 0 };
    const skip = (reason: string) => {
      summary.skipped++;
      summary.skipReasons[reason] = (summary.skipReasons[reason] ?? 0) + 1;
    };
    let stage = "prepare";
    try {
      await record({ kind: "soak-start", scenario, cycles });
      for (let iteration = 1; iteration <= cycles && !stopRequested; iteration++) {
        run = { scenario, iteration };
        summary.attempted++;
        stage = "prepare";
        await prepare(scenario);
        const previousShow = showNumber;
        sample("before-cycle");
        stage = "native-cycle";
        await invoke("debug_history_cycle", { scenario });
        stage = "show-timeout";
        await waitFor(() => showNumber > previousShow, "The probe did not receive clipboard-shown");
        await sleep(scenario === "rapid" ? 65 : 350);
        const result = lastSample?.show === showNumber ? lastSample.measurement : null;
        const reason = soakSkipReason(result);
        if (reason || !result) { skip(reason ?? "no-sample"); continue; }
        summary.evaluated++;
        if (!result.scroller?.clientHeight) summary.zeroViewport++;
        if (result.cards === 0) summary.noDomCards++;
        else if (result.inViewport === 0) summary.cardsOutsideViewport++;
      }
    } catch (error) {
      if (summary.attempted > summary.evaluated + summary.skipped) skip(stage);
      await record({ kind: "soak-error", scenario, error: String(error) });
      throw error;
    } finally {
      run = null;
      running = false;
      await record({ kind: "soak-end", ...summary });
    }
    return summary;
  }

  Object.assign(window, { dewclipHistory: {
    log: status.log,
    seed: (rows = 50_000) => invoke<number>("debug_history_seed", { rows }),
    copy: () => invoke<number>("debug_history_copy"),
    soak,
    stop: () => { stopRequested = true; },
  } });
  console.info("DewClip history diagnostics", status.log);
  if (status.automatic) {
    const { scenario, cycles } = status.automatic;
    console.info("DewClip history soak", await soak(scenario, cycles));
  }
}
