// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import ClipboardList from "../clipboard/ClipboardList";
import HistoryFilters from "./HistoryFilters";
import { useHistoryFilters } from "./useHistoryFilters";
import { useHistorySelection } from "./useHistorySelection";
import { HistorySearchBox } from "./SearchBox";
import { useHistorySearchDraft } from "./useHistorySearchDraft";
import { useHistory } from "./useHistory";
import { dateBounds, type HistorySource } from "./historyFilter";

const t = (key: string) => translations.zh[key as TranslationKey];
const sources: HistorySource[] = [
  { sourceKey: "备忘录", sourceApp: "备忘录", sourceAppPath: null, count: 2, copiedAt: Date.now() },
  { sourceKey: "/Applications/微信.app", sourceApp: "微信", sourceAppPath: "/Applications/微信.app", count: 1, copiedAt: null },
];

function Toolbar() {
  const filters = useHistoryFilters();
  const { liveSearch } = useHistorySearchDraft();
  const history = useHistory(liveSearch.search, "text", () => true, 0, false, filters.filter);
  const { selection } = useHistorySelection(history.items, history.query, history.readyForViewport, false);
  return <>
    <HistoryFilters filters={{ ...filters, sources }} t={t} locale="zh">
      <HistorySearchBox t={t} liveSearch={liveSearch} onClear={liveSearch.clear} />
    </HistoryFilters>
    <output>{history.query}</output>
    {filters.isFiltering && <ClipboardList t={t} loaded searching onShowAll={liveSearch.clear}
      items={history.items} onClearFilters={filters.clearFilters} hasMore={false} loading={false}
      show={null} queryReady historySelection={selection} selection={{ batchMode: false, batchIds: new Set() }}
      onLoadMore={history.loadMore} renderItem={(item) => item.content} />}
  </>;
}

function mount() {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  flushSync(() => root.render(<Toolbar />));
  return () => {
    flushSync(() => root.unmount());
    host.remove();
  };
}

const click = (selector: string) => flushSync(() => {
  const button = document.querySelector<HTMLButtonElement>(selector)!;
  button.focus();
  button.click();
});
const expectSearchFocus = () => expect(document.activeElement === document.querySelector(".searchbox-input")).toBe(true);
const query = () => JSON.parse(document.querySelector("output")!.textContent!);
const key = (input: HTMLInputElement, key: string) => flushSync(() => {
  input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
});
function inputValue(input: HTMLInputElement, value: string) {
  flushSync(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

test("choose a source by keyboard, apply a date immediately, Escape closes only the panel and chips clear independently", () => {
  const unmount = mount();
  try {
    const initial = query();
    click(".history-filter-trigger");
    expect(document.querySelector(".history-filter-panel .modal-title")?.textContent).toBe("筛选记录");
    const field = document.querySelector<HTMLInputElement>('[role="combobox"]')!;
    const options = document.querySelectorAll('[role="option"]');
    expect([...options].map((option) => option.querySelector("span")?.textContent)).toEqual(["备忘录", "微信"]);
    expect(document.querySelector(".history-sources img")).toBeNull();
    key(field, "ArrowDown");
    key(field, "ArrowDown");
    expect(field.getAttribute("aria-activedescendant")).toBe(options[1].id);
    key(field, "ArrowUp");
    key(field, "Enter");
    expect(query()).toEqual(["text", "", { sourceKey: "备忘录" }]);
    inputValue(field, "微信");
    expect(document.querySelectorAll('[role="option"]')).toHaveLength(1);
    key(field, "Enter");
    expect(query()[2]).toEqual({ sourceKey: sources[1].sourceKey });
    click(".history-date-presets button:nth-child(4)");
    expect(query()[2]).toEqual({ sourceKey: sources[1].sourceKey, dateField: "copied", ...dateBounds("lastWeek", new Date()) });
    click(".history-date-field button:last-child");
    key(field, "Escape");
    expectSearchFocus();
    expect(query()[2].dateField).toBe("first");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.querySelector(".history-filter-trigger")?.getAttribute("aria-pressed")).toBe("true");
    expect([...document.querySelectorAll(".history-chip")].map((chip) => chip.textContent)).toEqual(["微信", "首次记录：上周"]);
    expect(document.querySelector(".history-chip")?.getAttribute("aria-label")).toBe("移除筛选条件「微信」");
    click(".history-chip");
    expectSearchFocus();
    expect(query()[2].sourceKey).toBeUndefined();
    expect(document.querySelector(".empty-title")?.textContent).toBe("没有符合筛选条件的记录");
    click(".empty-reset");
    expectSearchFocus();
    expect(query()).toEqual(initial);
    expect(document.querySelector(".history-chip")).toBeNull();
  } finally {
    unmount();
  }
});

test("invalid end dates do not replace the active open range and clearing all resets the date mode", () => {
  const unmount = mount();
  try {
    click(".history-filter-trigger");
    click('[role="option"]');
    click(".history-date-field button:last-child");
    click(".history-date-presets button:last-child");
    const [start, end] = document.querySelectorAll<HTMLInputElement>("input[type=date]");
    inputValue(start, "2026-12-31");
    const open = query();
    expect(open[2]).toEqual({ sourceKey: "备忘录", dateField: "first", from: new Date(2026, 11, 31).getTime() });
    inputValue(end, "2026-12-30");
    expect(query()).toEqual(open);
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(t("filter_date_invalid"));
    inputValue(end, "2027-01-02");
    expect(query()[2].to).toBe(new Date(2027, 0, 3).getTime());
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(document.querySelector(".history-filter-chips")?.textContent).toMatch(/2026.*2027/);
    inputValue(start, "");
    expect(query()[2].from).toBeUndefined();
    click(".history-filter-panel .icon-button");
    expectSearchFocus();
    click(".history-chip:nth-child(2)");
    expectSearchFocus();
    expect(query()[2]).toEqual({ sourceKey: "备忘录" });
    click(".history-filter-chips .link-button");
    expectSearchFocus();
    expect(query()[2]).toBeNull();
    click(".history-filter-trigger");
    expect(document.querySelector(".history-date-field button")?.getAttribute("aria-pressed")).toBe("true");
  } finally {
    unmount();
  }
});
