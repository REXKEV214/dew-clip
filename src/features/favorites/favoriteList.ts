import type { FavoriteItem } from "../../shared/types";
import { entryMatchesType, isEditableEntry, type TypeFilter } from "../../shared/lib/clipboardTypes";
import type { PreviewEntry } from "../preview/useSpacePreview";
import { fileName } from "../clipboard/searchHighlight";

/** 常用语 holds text; 图片与文件 holds everything else (image, video, file). */
export type FavoriteTab = "text" | "media";
export const FAVORITE_TABS: FavoriteTab[] = ["text", "media"];

export const inTab = (item: FavoriteItem, tab: FavoriteTab) =>
  tab === "media" ? !isEditableEntry(item.content_type) : isEditableEntry(item.content_type);

export const favoritePreview = (item: FavoriteItem, fromFavoritesPanel = false): PreviewEntry => ({
  ...item, favorite: item, fromFavoritesPanel, is_pinned: false, timestamp: item.created_at,
  html_content: item.html_content ?? undefined,
  content: isEditableEntry(item.content_type) ? item.content : item.paths.join("\n"),
});

export const matchesFavoriteSearch = (item: FavoriteItem, query: string): boolean => {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const fields = [item.title ?? "", ...(item.tags ?? []), ...(isEditableEntry(item.content_type)
    ? [item.content, item.preview] : item.paths.map(fileName))].map((value) => value.toLowerCase());
  return needle.split(/\s+/u).every((word) => fields.some((field) => field.includes(word)));
};

export const matchesVisible = (item: FavoriteItem, tab: FavoriteTab, tag: string | null, query = "") =>
  inTab(item, tab) && (tag === null || (item.tags ?? []).includes(tag)) && matchesFavoriteSearch(item, query);

export const FAVORITE_RESULT_LIMIT = 3;

export function matchFavorites(items: FavoriteItem[], query: string, type: TypeFilter | null) {
  const words = query.trim().toLowerCase().split(/\s+/u);
  const titlesAndTags: FavoriteItem[] = [];
  const contents: FavoriteItem[] = [];
  let count = 0;
  let tab: FavoriteTab = "media";
  for (const item of items) {
    if (!entryMatchesType(item.content_type, type) || !matchesFavoriteSearch(item, query)) continue;
    count++;
    if (inTab(item, "text")) tab = "text";
    if (titlesAndTags.length === FAVORITE_RESULT_LIMIT) continue;
    const priority = [item.title ?? "", ...(item.tags ?? [])].some(field => words.some(word => field.toLowerCase().includes(word)));
    if (priority) titlesAndTags.push(item);
    else if (contents.length < FAVORITE_RESULT_LIMIT) contents.push(item);
  }
  const top = [...titlesAndTags, ...contents].slice(0, FAVORITE_RESULT_LIMIT);
  return { top, count, tab };
}

/**
 * Put a reordered visible list back into the full one. The visible items
 * trade the slots they already held; every other item keeps its place.
 */
export const mergeOrder = (
  all: FavoriteItem[],
  tab: FavoriteTab,
  tag: string | null,
  reordered: FavoriteItem[]
) => {
  let next = 0;
  return all.map((item) => (matchesVisible(item, tab, tag) ? reordered[next++] ?? item : item));
};
