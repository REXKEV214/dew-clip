import type { FavoriteItem, Translate } from "../../shared/types";
import { FavoriteContent } from "./FavoriteContent";
import { FAVORITE_RESULT_LIMIT } from "./favoriteList";

interface FavoriteSearchResultProps {
  item: FavoriteItem;
  t: Translate;
  query: string;
  index: number;
  count: number;
  noHistory: boolean;
  selected: boolean;
  shortcutNumber?: number;
  onViewAll: () => void;
  onPaste: (item: FavoriteItem) => void;
  onMenu: (item: FavoriteItem) => void;
}

export function FavoriteSearchResult({
  item, t, query, index, count, noHistory, selected, shortcutNumber, onViewAll, onPaste, onMenu,
}: FavoriteSearchResultProps) {
  const last = index + 1 === Math.min(count, FAVORITE_RESULT_LIMIT);
  return <>
    {index === 0 && <h3 className="search-favorites-heading">{t("favorites")}</h3>}
    <div
      id={`search-favorite-${item.id}`}
      className={`favorite-row search-favorite${selected ? " is-selected" : ""}`}
      data-search-favorite-id={item.id}
      onClick={() => onPaste(item)}
      onContextMenu={event => {
        event.preventDefault();
        onMenu(item);
      }}
    >
      <div className="favorite-item">
        <FavoriteContent item={item} t={t} query={query} compact />
        {shortcutNumber !== undefined && <kbd className="card-shortcut" aria-hidden="true">⌘{shortcutNumber}</kbd>}
      </div>
    </div>
    {last && count > FAVORITE_RESULT_LIMIT && (
      <button type="button" className="search-favorites-all" onClick={onViewAll}>
        {t("search_all_favorites").replace("{count}", String(count))}
      </button>
    )}
    {last && noHistory && <p role="status" className="search-no-history">{t("search_no_history")}</p>}
  </>;
}
