import { FileText, Play } from "lucide-react";
import type { FavoriteItem, Translate } from "../../shared/types";
import { isEditableEntry } from "../../shared/lib/clipboardTypes";
import { useImageThumbnail, useVideoThumbnail } from "../../shared/hooks/useImageThumbnail";
import { HighlightedParts } from "../clipboard/HighlightedParts";
import { fileName, findMatchedFilePath, hasMatch, matchedExcerpt, splitMatches } from "../clipboard/searchHighlight";
import { MAX_CARD_VISIBLE_TAGS } from "./favoriteTags";
import { moreFiles } from "./FavoriteEditorPreview";

const FavoriteMedia = ({ item, t, hasTitle, query, compact }: {
  item: FavoriteItem; t: Translate; hasTitle: boolean; query: string; compact: boolean;
}) => {
  const { path, parts } = findMatchedFilePath(item.paths, query);
  const image = useImageThumbnail(item.content_type === "image" ? path : null, true, item.created_at);
  const video = useVideoThumbnail(item.content_type === "video" ? path : null, item.created_at);
  const name = fileName(path);
  const label = (
    <span className="favorite-name" title={name}>{parts ? <HighlightedParts parts={parts} /> : name}</span>
  );
  if (item.content_type === "image" && !compact) {
    return (
      <span className="favorite-media is-image">
        {image && <img className="favorite-image" src={image} alt="" draggable={false} />}
        {parts && label}
      </span>
    );
  }
  const more = moreFiles(t, item);
  return (
    <span className={`favorite-media${hasTitle ? " has-title" : ""}`}>
      {item.content_type === "image" && (
        image ? <img className="favorite-thumb" src={image} alt="" draggable={false} /> : <span className="favorite-thumb" />
      )}
      {item.content_type === "video" && (
        <span className="favorite-thumb is-video">
          {video && <img src={video} alt="" draggable={false} />}
          <Play size={12} />
        </span>
      )}
      {item.content_type === "file" && <FileText size={20} className="favorite-file-icon" />}
      {label}
      {more && <span className="card-file-more">{more}</span>}
    </span>
  );
};

export const FavoriteContent = ({ item, t, query, compact = false }: {
  item: FavoriteItem; t: Translate; query: string; compact?: boolean;
}) => {
  const isText = isEditableEntry(item.content_type);
  const title = item.title?.trim() ?? "";
  const tags = item.tags ?? [];
  const hasTitle = title.length > 0;
  const searching = query !== "";
  // 后端预览会合并换行。主列表保留正文开头的两行，面板内搜索仍定位到命中处。
  const text = compact && isText
    ? (item.content || item.preview).slice(0, 500).split(/\r\n?|\n/u, 2).join("\n")
    : item.preview || item.content;
  const textMatch = isText && searching && !compact
    ? matchedExcerpt(item.preview, query) ?? matchedExcerpt(item.content, query)
    : null;
  const tagParts = tags.map((tag) => ({ tag, parts: splitMatches(tag, query) }));
  // Make a match visible even when its tag was behind the overflow pill.
  if (searching) tagParts.sort((a, b) => Number(hasMatch(b.parts)) - Number(hasMatch(a.parts)));
  const visibleTags = compact ? tagParts.filter(({ parts }) => hasMatch(parts)) : tagParts;
  const tagList = visibleTags.length > 0 && (
    <span className="favorite-card-tags" aria-label={visibleTags.map(({ tag }) => tag).join(", ")}>
      {visibleTags.slice(0, MAX_CARD_VISIBLE_TAGS).map(({ tag, parts }) => (
        <span key={tag} className="favorite-card-tag" title={tag}>
          <HighlightedParts parts={parts} />
        </span>
      ))}
      {visibleTags.length > MAX_CARD_VISIBLE_TAGS && (
        <span className="favorite-card-tag is-more" title={visibleTags.slice(MAX_CARD_VISIBLE_TAGS).map(({ tag }) => tag).join(", ")}>
          +{visibleTags.length - MAX_CARD_VISIBLE_TAGS}
        </span>
      )}
    </span>
  );
  const heading = hasTitle && (
    <span className="favorite-item-title" title={title}>
      <HighlightedParts parts={splitMatches(title, query)} />
    </span>
  );
  return (
    <div className="favorite-body">
      {compact && tagList ? <div className="search-favorite-title">{heading}{tagList}</div> : heading}
      {isText ? (
        <span className={`favorite-text${item.content_type === "code" ? " is-code" : ""}${hasTitle ? " has-title" : ""}`}>
          {searching ? <HighlightedParts parts={textMatch ?? splitMatches(text, query)} /> : text}
        </span>
      ) : (
        <FavoriteMedia item={item} t={t} hasTitle={hasTitle} query={query} compact={compact} />
      )}
      {!compact && tagList}
    </div>
  );
};
