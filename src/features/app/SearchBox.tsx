import { forwardRef, useImperativeHandle, useRef, useState } from "react";
import { ChevronLeft, CornerDownLeft, Search, X } from "lucide-react";
import type { Translate } from "../../shared/types";
import { useLiveSearchDraft, type LiveSearchController } from "../../shared/hooks/useLiveSearch";

export type SearchSelection = "all" | "end";

export function focusSearchInput(input: HTMLInputElement | null, selection: SearchSelection) {
  if (!input) return;
  input.focus({ preventScroll: true });
  if (selection === "all") input.select();
  else input.setSelectionRange(input.value.length, input.value.length);
}

export interface SearchBoxHandle {
  focus: (selection: SearchSelection) => void;
}

interface SearchBoxProps {
  t: Translate;
  value: string;
  onChange: (value: string) => void;
  onSubmit: (value: string) => void;
  onClear: () => void;
  onCompositionStart: () => void;
  onCompositionEnd: (value: string) => void;
  pending: boolean;
}

const SearchBox = forwardRef<SearchBoxHandle, SearchBoxProps>(({
  t, value, onChange, onSubmit, onClear, onCompositionStart, onCompositionEnd, pending,
}, ref) => {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [focused, setFocused] = useState(false);
  const active = value.length > 0;
  const label = t("search_placeholder");

  useImperativeHandle(ref, () => ({
    focus: selection => focusSearchInput(inputRef.current, selection),
  }), []);

  const canCollapse = active && !pending;
  const clear = () => {
    onClear();
    inputRef.current?.focus();
  };

  return (
    <form
      className={`searchbox${active ? " is-active" : ""}`}
      onSubmit={(event) => {
        event.preventDefault();
        if (pending) onSubmit(value);
      }}
    >
      <span className="searchbox-icon" aria-hidden="true">
        <Search size={15} />
      </span>
      <input
        ref={inputRef}
        className="searchbox-input"
        type="text"
        aria-label={label}
        placeholder={label}
        aria-keyshortcuts="Meta+f"
        autoComplete="off"
        autoCorrect="off"
        spellCheck={false}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onCompositionStart={onCompositionStart}
        onCompositionEnd={(event) => onCompositionEnd(event.currentTarget.value)}
      />
      {value && (
        <button
          type="button"
          className="searchbox-clear"
          title={t("search_clear")}
          aria-label={t("search_clear")}
          onMouseDown={(event) => event.preventDefault()}
          onClick={clear}
        >
          <X size={12} />
        </button>
      )}
      <button
        type={canCollapse ? "button" : "submit"}
        className="searchbox-button"
        tabIndex={active ? 0 : -1}
        aria-label={canCollapse ? t("search_close") : label}
        title={canCollapse ? t("search_close") : undefined}
        // Keeps the input focused, so the box doesn't start closing mid-click.
        onMouseDown={(event) => event.preventDefault()}
        onClick={canCollapse ? clear : undefined}
      >
        {canCollapse ? <ChevronLeft size={14} /> : <CornerDownLeft size={14} />}
        {canCollapse ? t("search_close") : label}
      </button>
      {!active && !focused && <kbd className="search-shortcut" aria-hidden="true">⌘ F</kbd>}
    </form>
  );
});

SearchBox.displayName = "SearchBox";

export default SearchBox;

/** The toolbar renders the draft while the history follows only the applied query. */
export const HistorySearchBox = forwardRef<SearchBoxHandle, {
  t: Translate;
  liveSearch: LiveSearchController;
  settled: boolean;
  onClear: () => void;
}>(({ t, liveSearch, settled, onClear }, ref) => {
  const draft = useLiveSearchDraft(liveSearch);
  return (
    <SearchBox
      ref={ref}
      t={t}
      value={draft}
      onChange={liveSearch.change}
      onSubmit={liveSearch.flush}
      onClear={onClear}
      onCompositionStart={liveSearch.startComposition}
      onCompositionEnd={liveSearch.endComposition}
      pending={draft.trim() !== liveSearch.search || !settled}
    />
  );
});

HistorySearchBox.displayName = "HistorySearchBox";
