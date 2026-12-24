import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import { dateBounds, dateLabel, historyFilter, reversedDates } from "./historyFilter";

const t = (key: string) => translations.zh[key as TranslationKey];
const friday = new Date(2027, 0, 1, 17, 30);
const local = (year: number, month: number, day: number) => new Date(year, month - 1, day).getTime();

test("relative dates count local days and last week spans Monday through Sunday", () => {
  expect(dateBounds("today", friday)).toEqual({ from: local(2027, 1, 1), to: local(2027, 1, 2) });
  expect(dateBounds("yesterday", friday)).toEqual({ from: local(2026, 12, 31), to: local(2027, 1, 1) });
  expect(dateBounds("last7", friday)).toEqual({ from: local(2026, 12, 26), to: local(2027, 1, 2) });
  expect(dateBounds("last30", friday)).toEqual({ from: local(2026, 12, 3), to: local(2027, 1, 2) });
  for (const day of [new Date(2026, 11, 28), friday, new Date(2027, 0, 3)]) {
    expect(dateBounds("lastWeek", day)).toEqual({ from: local(2026, 12, 21), to: local(2026, 12, 28) });
  }
});

test("both DST transitions end at the next local midnight, including a single-day custom range", () => {
  for (const [date, month, day] of [["2026-03-08", 3, 8], ["2026-11-01", 11, 1]] as const) {
    const expected = { from: local(2026, month, day), to: local(2026, month, day + 1) };
    expect(dateBounds({ start: date, end: date }, friday)).toEqual(expected);
    expect(dateBounds("today", new Date(2026, month - 1, day, 13))).toEqual(expected);
    expect(dateBounds("yesterday", new Date(2026, month - 1, day + 1))).toEqual(expected);
  }
});

test("open endpoints, empty date controls, reversed dates, and a range across years", () => {
  const start = "2026-12-31";
  const end = "2027-01-03";
  const from = local(2026, 12, 31);
  const to = local(2027, 1, 4);
  expect(historyFilter("Notes", "first", { start, end: "" }, friday))
    .toEqual({ sourceKey: "Notes", dateField: "first", from });
  expect(historyFilter(undefined, "copied", { start: "", end }, friday)).toEqual({ dateField: "copied", to });
  expect(historyFilter("Notes", "first", { start: "", end: "" }, friday)).toEqual({ sourceKey: "Notes" });
  expect(historyFilter(undefined, "first", null, friday)).toBeUndefined();
  expect(dateLabel({ start, end }, "zh", t)).toMatch(/2026.*2027/);
  expect(dateLabel({ start: "", end }, "zh", t)).toContain("截至");
  expect(dateLabel({ start, end: "" }, "zh", t)).toContain("起");
  expect(reversedDates({ start: end, end: start })).toBe(true);
  expect(() => dateBounds({ start: end, end: start }, friday)).toThrow(RangeError);
});
