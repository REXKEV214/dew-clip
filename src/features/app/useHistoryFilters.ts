import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import { historyFilter, midnight, type DateField, type DateRange, type HistorySource } from "./historyFilter";

function useHistorySources(open: boolean) {
  const [sources, setSources] = useState<HistorySource[] | "loading" | "error">("loading");
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!open || !isTauriRuntime()) return;
    let cancelled = false;
    setSources("loading");
    invoke<HistorySource[]>("list_history_sources").then((items) => {
      if (!cancelled) setSources(items);
    }, (error) => {
      if (cancelled) return;
      console.error("History sources failed to load", error);
      setSources("error");
    });
    return () => { cancelled = true; };
  }, [open, attempt]);
  return { sources, retry: () => setAttempt((value) => value + 1) };
}

export function useHistoryFilters() {
  const [open, setOpen] = useState(false);
  const [source, setSource] = useState<HistorySource | null>(null);
  const [range, setRange] = useState<DateRange | null>(null);
  const [dateField, setDateField] = useState<DateField>("copied");
  const [today, setToday] = useState(() => midnight(new Date()));
  const { sources, retry } = useHistorySources(open);

  useEffect(() => {
    if (typeof range !== "string") return;
    let timer: number;
    const update = () => {
      window.clearTimeout(timer);
      const now = new Date();
      setToday(midnight(now));
      timer = window.setTimeout(update, midnight(now, 1) - now.getTime());
    };
    update();
    document.addEventListener("visibilitychange", update);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, [range]);

  const filter = useMemo(() => historyFilter(source?.sourceKey, dateField, range, new Date(today)),
    [source?.sourceKey, dateField, range, today]);
  const clearFilters = useCallback(() => {
    setSource(null);
    setRange(null);
    setDateField("copied");
    setOpen(false);
  }, []);

  return {
    open, setOpen, sources, retry, source, setSource, range, setRange, dateField, setDateField,
    filter, isFiltering: Boolean(filter), clearFilters,
  };
}

export type HistoryFiltersState = ReturnType<typeof useHistoryFilters>;
