import type { Locale, Translate } from "../../shared/types";

export interface HistorySource {
  sourceKey: string;
  sourceApp: string;
  sourceAppPath: string | null;
  count: number;
  copiedAt: number | null;
}

export type DateField = "copied" | "first";
export interface HistoryFilter {
  sourceKey?: string;
  dateField?: DateField;
  from?: number;
  to?: number;
}

export const DATE_PRESETS = ["today", "yesterday", "last7", "lastWeek", "last30"] as const;
export type CustomDates = { start: string; end: string };
export type DateRange = typeof DATE_PRESETS[number] | CustomDates;

// 按本地日历移到指定日期的零点。夏令时切换时相邻零点可能不相隔 24 小时。
export function midnight(day: Date, offset = 0) {
  const date = new Date(day);
  date.setDate(date.getDate() + offset);
  return date.setHours(0, 0, 0, 0);
}

const localDate = (value: string) => new Date(`${value}T00:00:00`);

export const reversedDates = ({ start, end }: CustomDates) =>
  Boolean(start && end && localDate(start) > localDate(end));

export function dateBounds(range: DateRange | null, today: Date) {
  if (range === null) return {};
  if (typeof range === "object") {
    if (reversedDates(range)) throw new RangeError("Invalid history date range");
    return {
      from: range.start ? localDate(range.start).getTime() : undefined,
      to: range.end ? midnight(localDate(range.end), 1) : undefined,
    };
  }
  if (range === "lastWeek") {
    const monday = -((today.getDay() + 6) % 7);
    return { from: midnight(today, monday - 7), to: midnight(today, monday) };
  }
  if (range === "yesterday") return { from: midnight(today, -1), to: midnight(today) };
  const days = range === "last7" ? 7 : range === "last30" ? 30 : 1;
  return { from: midnight(today, 1 - days), to: midnight(today, 1) };
}

export function historyFilter(
  sourceKey: string | undefined, dateField: DateField, range: DateRange | null, today: Date,
): HistoryFilter | undefined {
  const { from, to } = dateBounds(range, today);
  if (from === undefined && to === undefined) return sourceKey ? { sourceKey } : undefined;
  return { sourceKey, dateField, from, to };
}

export function dateLabel(range: DateRange, locale: Locale, t: Translate) {
  if (typeof range === "string") return t(`filter_${range}`);
  const start = range.start && localDate(range.start);
  const end = range.end && localDate(range.end);
  if (!start && !end) return "";
  const year = new Date().getFullYear();
  const showYear = (start && start.getFullYear() !== year) || (end && end.getFullYear() !== year);
  const formatter = new Intl.DateTimeFormat(locale, {
    year: showYear ? "numeric" : undefined, month: "short", day: "numeric",
  });
  if (start && end) {
    return range.start === range.end ? formatter.format(start) : `${formatter.format(start)} – ${formatter.format(end)}`;
  }
  if (start) return t("filter_since").replace("{date}", formatter.format(start));
  return end ? t("filter_until").replace("{date}", formatter.format(end)) : "";
}
