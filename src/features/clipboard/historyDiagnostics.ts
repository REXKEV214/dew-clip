import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TYPE_FILTERS } from "../../shared/lib/clipboardTypes";

type Scenario = "top" | "middle" | "empty" | "idle" | "rapid" | "silent";
type Status = { log: string; automatic: Scenario | null };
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
  const paddingTop = scroll?.querySelector<HTMLElement>("[data-testid='virtuoso-item-list']");
  const center = viewport && viewport.width > 0 && viewport.height > 0
    ? document.elementFromPoint(viewport.x + viewport.width / 2, viewport.y + viewport.height / 2)
    : null;
  const inViewport = viewport ? cards.filter((card) => {
    const { top, bottom, left, right, width, height } = card.getBoundingClientRect();
    return width > 0 && height > 0 &&
      top < Math.min(viewport.bottom, window.innerHeight) && bottom > Math.max(viewport.top, 0) &&
      left < Math.min(viewport.right, window.innerWidth) && right > Math.max(viewport.left, 0);
  }).length : 0;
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
    paddingTop: paddingTop ? getComputedStyle(paddingTop).paddingTop : null,
    cards: cards.length,
    inViewport,
    firstCards: cards.slice(0, 3).map(rect),
    centerHit: center ? { tag: center.tagName, className: center.getAttribute("class"),
      inCard: Boolean(center.closest(".card")) } : null,
  };
}

const record = (sample: object) => invoke<void>("debug_history_sample", { sample });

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
  const status = await invoke<Status | null>("debug_history_status");
  if (!status) return;

  let showNumber = 0;
  let shownAt: number | null = null;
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
  const onVisibilityChange = () => {
    if (!document.hidden) sample("visible");
    else clear();
  };
  document.addEventListener("visibilitychange", onVisibilityChange);
  await Promise.all([
    listen("clipboard-hidden", () => { clear(); shownAt = null; }),
    listen("clipboard-shown", () => {
      clear();
      showNumber++;
      shownAt = performance.now();
      sample("0ms");
      timers = delayedSamples.map((ms) => window.setTimeout(() => sample(`${ms}ms`), ms));
    }),
  ]);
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
    const summary = { scenario, attempted: 0, evaluated: 0,
      noDomCards: 0, cardsOutsideViewport: 0, zeroViewport: 0 };
    try {
      await record({ kind: "soak-start", scenario, cycles });
      for (let iteration = 1; iteration <= cycles && !stopRequested; iteration++) {
        await prepare(scenario);
        run = { scenario, iteration };
        const previousShow = showNumber;
        sample("before-cycle");
        summary.attempted++;
        await invoke("debug_history_cycle", { scenario });
        await waitFor(() => showNumber > previousShow, "The probe did not receive clipboard-shown");
        await sleep(scenario === "rapid" ? 65 : 350);
        const result = lastSample?.show === showNumber ? lastSample.measurement : null;
        if (result?.visibilityState !== "visible" || !result.queryReady || !result.items) continue;
        summary.evaluated++;
        if (!result.scroller?.clientHeight) summary.zeroViewport++;
        if (result.cards === 0) summary.noDomCards++;
        else if (result.inViewport === 0) summary.cardsOutsideViewport++;
      }
    } catch (error) {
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
  if (status.automatic) console.info("DewClip history soak", await soak(status.automatic));
}
