import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { AppWindow, Check, Search, SlidersHorizontal, X } from "lucide-react";
import AppModal from "../../shared/components/AppModal";
import { useNativeIcon } from "../../shared/hooks/useImageThumbnail";
import type { Locale, Translate } from "../../shared/types";
import { DATE_PRESETS, dateLabel, reversedDates, type CustomDates, type HistorySource } from "./historyFilter";
import type { HistoryFiltersState } from "./useHistoryFilters";
import "./historyFilters.css";

interface FilterProps {
  filters: HistoryFiltersState;
  t: Translate;
}

function SourceIcon({ path }: { path: string | null }) {
  const icon = useNativeIcon("app", path ?? undefined);
  return icon ? <img src={icon} alt="" draggable={false} /> : <AppWindow size={19} aria-hidden />;
}

function SourcePicker({ filters, t }: FilterProps) {
  const { sources, source, setSource, retry } = filters;
  const [search, setSearch] = useState("");
  const [active, setActive] = useState(-1);
  const listId = useId();
  const term = search.trim().toLowerCase();
  const apps = Array.isArray(sources) ? sources.filter((app) =>
    app.sourceApp.toLowerCase().includes(term) || app.sourceKey.toLowerCase().includes(term)) : [];
  const activeId = apps[active] ? `${listId}-${active}` : undefined;
  const select = (app: HistorySource) => setSource(source?.sourceKey === app.sourceKey ? null : app);

  useLayoutEffect(() => {
    if (activeId) document.getElementById(activeId)?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  return <>
    <div className="app-selector-search">
      <Search size={15} className="app-selector-search-icon" aria-hidden />
      <input
        data-autofocus
        role="combobox"
        aria-autocomplete="list"
        aria-expanded="true"
        aria-controls={listId}
        aria-activedescendant={activeId}
        aria-label={t("history_source_search")}
        placeholder={t("history_source_search")}
        autoComplete="off"
        spellCheck={false}
        value={search}
        onChange={(event) => {
          setSearch(event.target.value);
          setActive(0);
        }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || !apps.length) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            const last = apps.length - 1;
            setActive(event.key === "ArrowDown" ? Math.min(active + 1, last) : active < 0 ? last : Math.max(0, active - 1));
          } else if (event.key === "Enter") {
            event.preventDefault();
            select(apps[active] ?? apps[0]);
          }
        }}
      />
    </div>
    <div id={listId} className="history-sources" role="listbox" aria-label={t("history_source")}>
      {apps.map((app, index) => {
        const selected = app.sourceKey === source?.sourceKey;
        return <button
          key={app.sourceKey}
          type="button"
          id={`${listId}-${index}`}
          role="option"
          aria-selected={selected}
          tabIndex={-1}
          title={app.sourceKey}
          className={`app-selector-option${active === index ? " is-selected" : ""}`}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => {
            setActive(index);
            select(app);
          }}
        >
          <SourceIcon path={app.sourceAppPath} />
          <span className="app-selector-option-label">{app.sourceApp}</span>
          {selected && <Check size={15} strokeWidth={2.5} aria-hidden />}
          <span className="history-source-count">{app.count.toLocaleString()}</span>
        </button>;
      })}
    </div>
    {!apps.length && <div className="app-selector-status" role="status">
      {sources === "error" ? <>
        {t("history_source_failed")} <button type="button" className="link-button" onClick={retry}>{t("history_retry")}</button>
      </> : t(sources === "loading" ? "loading" : "history_source_empty")}
    </div>}
  </>;
}

function CustomRange({ range, onChange, t }: {
  range: CustomDates;
  onChange: (next: CustomDates) => void;
  t: Translate;
}) {
  const [draft, setDraft] = useState(range);
  const invalid = reversedDates(draft);
  const message = useId();
  return <>
    <div className="history-custom-dates">
      {(["start", "end"] as const).map((field) => <label key={field}>
        {t(`filter_${field}`)}
        <input type="date" value={draft[field]} aria-invalid={invalid} aria-describedby={invalid ? message : undefined}
          onChange={(event) => {
            const next = { ...draft, [field]: event.target.value };
            setDraft(next);
            if (!reversedDates(next)) onChange(next);
          }} />
      </label>)}
    </div>
    {invalid && <p id={message} className="history-date-error" role="alert">{t("filter_date_invalid")}</p>}
  </>;
}

function DatePicker({ filters, t }: FilterProps) {
  const { range, setRange, dateField, setDateField } = filters;
  const custom = range !== null && typeof range === "object";
  return <>
    <div className="history-date-field">
      {(["copied", "first"] as const).map((field) =>
        <button type="button" key={field} aria-pressed={dateField === field} onClick={() => setDateField(field)}>
          {t(`filter_${field}`)}
        </button>)}
    </div>
    <div className="history-date-presets">
      {DATE_PRESETS.map((preset) =>
        <button type="button" key={preset} aria-pressed={range === preset}
          onClick={() => setRange(range === preset ? null : preset)}>{t(`filter_${preset}`)}</button>)}
      <button type="button" aria-pressed={custom}
        onClick={() => setRange(custom ? null : { start: "", end: "" })}>{t("filter_custom")}</button>
    </div>
    {custom && <CustomRange range={range} onChange={setRange} t={t} />}
  </>;
}

function FilterChips({ filters, locale, t }: FilterProps & { locale: Locale }) {
  const { source, setSource, range, setRange, dateField, clearFilters } = filters;
  const date = range && dateLabel(range, locale, t);
  const chip = (label: string, remove: () => void) =>
    <button type="button" className="history-chip" title={label}
      aria-label={t("remove_filter").replace("{filter}", label)} onClick={remove}>
      <span>{label}</span><X size={12} aria-hidden />
    </button>;
  return <div className="history-filter-chips">
    {source && chip(source.sourceApp, () => setSource(null))}
    {date && chip(dateField === "first" ? t("filter_first_label").replace("{date}", date) : date, () => setRange(null))}
    <button type="button" className="link-button" onClick={clearFilters}>{t("clear_filters")}</button>
  </div>;
}

export default function HistoryFilters({ filters, locale, t, children }: FilterProps & { locale: Locale; children: ReactNode }) {
  const { open, setOpen, isFiltering, source, range } = filters;
  const anchor = useRef<HTMLDivElement>(null);
  const previous = useRef({ open, source, range });
  const [position, setPosition] = useState<CSSProperties>();
  const close = () => setOpen(false);

  // 等 AppModal 归还焦点后再聚焦输入框，保留原来的光标位置供输入法继续输入。
  useEffect(() => {
    const last = previous.current;
    previous.current = { open, source, range };
    if (!open && (last.open || (last.source && !source) || (last.range && !range))) {
      anchor.current?.querySelector<HTMLInputElement>(".searchbox-input")?.focus({ preventScroll: true });
    }
  }, [open, source, range]);

  useLayoutEffect(() => {
    const host = anchor.current;
    if (!open || !host) return;
    const place = () => {
      const { bottom, left, width } = host.getBoundingClientRect();
      setPosition({ left, width, top: bottom + 8, maxHeight: window.innerHeight - bottom - 20 });
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(host);
    window.addEventListener("resize", place);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
    };
  }, [open, isFiltering]);

  return <div ref={anchor}>
    <div className="history-search-row">
      {children}
      <button className="history-filter-trigger" type="button" aria-haspopup="dialog"
        aria-expanded={open} aria-pressed={isFiltering}
        aria-label={t("history_filters")} title={t("history_filters")} onClick={() => setOpen(true)}>
        <SlidersHorizontal size={17} aria-hidden />
      </button>
    </div>
    {isFiltering && <FilterChips filters={filters} locale={locale} t={t} />}
    <AppModal open={open} onClose={close} ariaLabel={t("history_filters")}
      overlayClassName="history-filter-overlay" panelClassName="history-filter-panel" panelStyle={position}>
      <div className="modal-panel-header">
        <h2 className="modal-title">{t("history_filters")}</h2>
        <button type="button" className="icon-button" aria-label={t("close")} onClick={close}><X size={15} /></button>
      </div>
      <SourcePicker filters={filters} t={t} />
      <DatePicker filters={filters} t={t} />
    </AppModal>
  </div>;
}
