import { TYPE_FILTERS, toggleTypeFilter, type TypeFilter } from "../../shared/lib/clipboardTypes";
import type { Translate } from "../../shared/types";

interface TypeTabsProps {
  t: Translate;
  value: TypeFilter | null;
  onChange: (filter: TypeFilter | null) => void;
}

const TypeTabs = ({ t, value, onChange }: TypeTabsProps) => (
  <div className="type-tabs" role="tablist" aria-label={t("history_types")}>
    <button
      type="button"
      role="tab"
      aria-selected={value === null}
      className={`type-tab${value === null ? " is-active" : ""}`}
      onClick={() => onChange(null)}
    >
      {t("type_all")}
    </button>
    {TYPE_FILTERS.map((type) => (
      <button
        key={type}
        data-type={type}
        type="button"
        role="tab"
        aria-selected={value === type}
        className={`type-tab${value === type ? " is-active" : ""}`}
        onClick={() => onChange(toggleTypeFilter(value, type))}
      >
        {t(`type_${type}`)}
      </button>
    ))}
  </div>
);

export default TypeTabs;
