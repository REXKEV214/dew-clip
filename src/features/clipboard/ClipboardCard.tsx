import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent } from "react";
import { ArrowUpToLine, Check, FileText, ImageOff, Languages, Pencil, Play, ScanText, Trash2 } from "lucide-react";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { entryKey, isEditableEntry, isTextEntry } from "../../shared/lib/clipboardTypes";
import { fileName, findMatchedFilePath, hasMatch, splitMatches, type TextPart } from "./searchHighlight";
import { HighlightedParts } from "./HighlightedParts";
import { formatAge } from "../../shared/lib/formatAge";
import { displayWidth } from "../../shared/lib/joinWrappedLines";
import { setBounded } from "../../shared/lib/boundedCache";
import { useImageThumbnail, useNativeIcon, useVideoThumbnail } from "../../shared/hooks/useImageThumbnail";
import { cardImageBox, type ImageSize } from "./cardImage";
import { subscribeClock } from "./useNow";

interface ClipboardCardProps {
  item: ClipboardEntry;
  t: Translate;
  selected: boolean;
  /** 批量粘贴: a tick circle replaces the actions and clicks select. */
  batchMode: boolean;
  batchChecked: boolean;
  shortcutNumber?: number;
  onPaste: (item: ClipboardEntry) => void;
  onToggleBatch: (item: ClipboardEntry) => void;
  onContextMenu: (item: ClipboardEntry) => void;
  onEdit: (item: ClipboardEntry) => void;
  onTogglePin: (item: ClipboardEntry) => void;
  onDelete: (item: ClipboardEntry) => void;
  /** Images only: OCR the picture and paste the text. */
  onPasteAsText: (item: ClipboardEntry) => void;
  /** 翻译 (macOS 26+, 文本 cards): opens the translate panel. Absent: no button. */
  onTranslate?: (item: ClipboardEntry) => void;
  /** The search the list is showing: its words are lit in the card's text. */
  searchTerm: string;
}

const SourceIcon = ({ path }: { path?: string }) => {
  const icon = useNativeIcon("app", path);
  return icon ? <img className="card-app-icon" src={icon} alt="" draggable={false} /> : null;
};
/** Per entry, so a card scrolled back into view has its height right away. */
const imageSizes = new Map<string, ImageSize>();
const IMAGE_SIZE_LIMIT = 500;

const ImagePreview = ({ item, t }: { item: ClipboardEntry; t: Translate }) => {
  const missing = item.is_external && item.file_preview_exists === false;
  // Captured attachments are named by their bytes. In-place edits to external
  // files still need the preview refresh timestamp.
  const isCapturedAttachment = /\/attachments\/img_(?:[0-9a-f]{1,16}\.(?:png|jpg|gif|webp|bmp|heic)|[0-9a-f]{16}\/[^/]+)$/.test(item.content);
  const sizeKey = JSON.stringify([
    item.id, item.created_at, item.content.startsWith("data:") ? null : item.content,
    isCapturedAttachment ? null : item.timestamp,
  ]);
  const storedSize = item.image_width && item.image_height ? { width: item.image_width, height: item.image_height } : undefined;
  const src = useImageThumbnail(
    missing ? null : item.content,
    item.is_external,
    isCapturedAttachment ? undefined : item.timestamp,
    item.id < 0 || !storedSize || !isCapturedAttachment ? entryKey(item) : undefined,
    Boolean(item.is_external && !isCapturedAttachment),
  );
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [measured, setMeasured] = useState<{ key: string; size: ImageSize }>();
  const size = (measured?.key === sizeKey ? measured.size : imageSizes.get(sizeKey)) ?? storedSize;
  if (missing || (src !== null && failedSrc === src)) {
    return (
      <div className="card-missing">
        <ImageOff size={18} />
        <span>{t("image_missing")}</span>
      </div>
    );
  }
  return (
    <div className="card-image-frame">
      {!src && size && <div style={cardImageBox(size)} aria-hidden="true" />}
      {src && (
        <img
          src={src}
          alt=""
          className="card-image"
          style={size ? cardImageBox(size) : undefined}
          decoding="async"
          draggable={false}
          onLoad={(event) => {
            const { naturalWidth: width, naturalHeight: height } = event.currentTarget;
            if (!width || !height) return;
            const loaded = { width, height };
            if (size && cardImageBox(size).width === cardImageBox(loaded).width &&
                Math.abs(width * size.height / size.width - height) <= 1) return;
            setBounded(imageSizes, sizeKey, loaded, IMAGE_SIZE_LIMIT);
            setMeasured({ key: sizeKey, size: loaded });
          }}
          onError={() => setFailedSrc(src)}
        />
      )}
    </div>
  );
};

type FileMatch = ReturnType<typeof findMatchedFilePath>;

const FileName = ({ path, parts }: FileMatch) => {
  const name = fileName(path);
  return <span className="card-file-name" title={name}>{parts ? <HighlightedParts parts={parts} /> : name}</span>;
};

const VideoPreview = ({ file, item }: { file: FileMatch; item: ClipboardEntry }) => {
  const cover = useVideoThumbnail(file.path, item.timestamp, item.id < 0 ? entryKey(item) : undefined);
  return (
    <div className="card-file">
      <div className="card-video-cover">
        {cover && <img src={cover} alt="" draggable={false} />}
        <Play size={14} />
      </div>
      <FileName {...file} />
    </div>
  );
};

const FilePreview = ({ file, count, t }: { file: FileMatch; count: number; t: Translate }) => {
  const { path } = file;
  const icon = useNativeIcon("file", path);
  return (
    <div className="card-file">
      {icon ? <img className="card-file-icon" src={icon} alt="" draggable={false} /> : <FileText size={26} />}
      <FileName {...file} />
      {count > 1 && (
        <span className="card-file-more">{t("more_files").replace("{count}", String(count - 1))}</span>
      )}
    </div>
  );
};

/** The words found by a search, and the text they were found in. */
interface TextMatch {
  parts: TextPart[];
}

const pendingHighlights = new Set<HTMLDivElement>();
let highlightFrame: number | null = null;

function measureHighlights() {
  highlightFrame = null;
  const measurements = [];
  for (const box of pendingHighlights) {
    const mark = box.querySelector("mark");
    if (!box.isConnected || !(mark instanceof HTMLElement)) continue;
    const lineHeight = parseFloat(getComputedStyle(box).lineHeight) || 19;
    const lineTop = mark.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop;
    const line = Math.floor(lineTop / lineHeight + 0.01);
    const visibleHeight = box.clientHeight;
    const visibleLines = Math.round(visibleHeight / lineHeight);
    const maxScroll = Math.max(0, box.scrollHeight - visibleHeight);
    const middle = Math.floor((visibleLines - 1) / 2);
    const top = line < visibleLines ? 0 : Math.min((line - middle) * lineHeight, maxScroll);
    measurements.push({ box, top, maxScroll });
  }
  pendingHighlights.clear();
  for (const { box, top, maxScroll } of measurements) {
    box.scrollTop = top;
    box.classList.toggle("is-cut-top", top > 0);
    box.classList.toggle("is-cut-bottom", top < maxScroll - 1);
  }
}

const findTextMatch = (item: ClipboardEntry, term: string): TextMatch | null => {
  if (!term.trim()) return null;
  const excerpt = item.match_excerpt;
  if (excerpt?.source === "ocr" && item.content_type === "image") {
    return { parts: splitMatches(excerpt.text.replace(/[\r\n\u2028\u2029]+/gu, " "), term) };
  }
  if (!isTextEntry(item.content_type)) return null;
  if (excerpt?.source === "content") return { parts: splitMatches(excerpt.text, term) };
  for (const text of [item.preview, item.content]) {
    if (!text) continue;
    const parts = splitMatches(text, term);
    if (hasMatch(parts)) return { parts };
  }
  return null;
};

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function imageTextPrefix(text: string) {
  const characters = graphemes.segment(text);
  let width = 0;
  let start = text.length;
  while (start > 0) {
    const { index, segment } = characters.containing(start - 1);
    width += Math.min(2, displayWidth(segment));
    if (width > 16) return "…" + text.slice(start).trimStart();
    start = index;
  }
  return text;
}

const ImageTextMatch = ({ parts, t }: TextMatch & { t: Translate }) => {
  const context = parts.length > 1 && !parts[0].match ? imageTextPrefix(parts[0].text) : "";
  const before = context.trimEnd();
  return (
    <div className="card-ocr">
      <span className="card-ocr-label">{t("search_image_text")}</span>
      <span className="card-ocr-text">
        {before && <span className="card-ocr-before"><bdi>{before}</bdi></span>}
        <span className="card-ocr-match">
          {context.slice(before.length)}<HighlightedParts parts={context ? parts.slice(1) : parts} />
        </span>
      </span>
    </div>
  );
};

/**
 * Card text with the searched words lit. The card shows three lines; when the
 * first word found is below them, the text scrolls up so it shows, one line of
 * context above it where there is room.
 */
const HighlightedText = ({ match, isCode }: { match: TextMatch; isCode: boolean }) => {
  const boxRef = useRef<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    pendingHighlights.add(box);
    highlightFrame ??= requestAnimationFrame(measureHighlights);
    return () => {
      pendingHighlights.delete(box);
      if (pendingHighlights.size === 0 && highlightFrame !== null) {
        cancelAnimationFrame(highlightFrame);
        highlightFrame = null;
      }
    };
  }, [match]);

  return (
    <div ref={boxRef} className={`card-text is-searched${isCode ? " is-code" : ""}`}>
      <HighlightedParts parts={match.parts} />
    </div>
  );
};

const CardBody = ({ item, t, match }: { item: ClipboardEntry; t: Translate; match: TextMatch | null }) => {
  switch (item.content_type) {
    case "image":
      return <>
        <ImagePreview item={item} t={t} />
        {match && <ImageTextMatch parts={match.parts} t={t} />}
      </>;
    default:
      if (match) return <HighlightedText match={match} isCode={item.content_type === "code"} />;
      return (
        <div className={`card-text${item.content_type === "code" ? " is-code" : ""}`}>
          {item.preview || item.content}
        </div>
      );
  }
};

const CardAge = memo(({ timestamp }: { timestamp: number }) => {
  const [age, setAge] = useState(() => formatAge(timestamp));
  useEffect(() => {
    const update = (now: number) => setAge(formatAge(timestamp, now));
    update(Date.now());
    return subscribeClock(update);
  }, [timestamp]);
  return <time className="card-time">{age}</time>;
});

const ClipboardCard = ({
  item,
  t,
  selected,
  batchMode,
  batchChecked,
  shortcutNumber,
  onPaste,
  onToggleBatch,
  onContextMenu,
  onEdit,
  onTogglePin,
  onDelete,
  onPasteAsText,
  onTranslate,
  searchTerm,
}: ClipboardCardProps) => {
  const match = useMemo(() => findTextMatch(item, searchTerm), [item, searchTerm]);
  const paths = useMemo(
    () => item.content_type === "file" || item.content_type === "video"
      ? item.content.split("\n").filter((path) => path.trim())
      : null,
    [item.content, item.content_type]
  );
  const file = useMemo(() => paths && findMatchedFilePath(paths, searchTerm), [paths, searchTerm]);
  const copy = item.matched_copy;
  const appName = copy ? copy.source_app || t("history_source_unknown") : item.source_app;
  const appParts = useMemo(() => searchTerm.trim() ? splitMatches(appName, searchTerm) : null, [appName, searchTerm]);
  const searchHit = Boolean(match || file?.parts || (appParts && hasMatch(appParts))) || (searchTerm.trim() !== "" && item.ocr_match === true);
  const body = file && paths
    ? item.content_type === "video"
      ? <VideoPreview file={file} item={item} />
      : <FilePreview key={file.path} file={file} count={paths.length} t={t} />
    : <CardBody item={item} t={t} match={match} />;

  const action = (handler: (entry: ClipboardEntry) => void) => (event: MouseEvent) => {
    event.stopPropagation();
    handler(item);
  };

  return (
    <div
      id={`clipboard-item-${item.id}`}
      data-kind={item.content_type}
      className={`card${selected ? " is-selected" : ""}${batchChecked ? " is-checked" : ""}${searchHit ? " is-search-hit" : ""}`}
      onClick={() => (batchMode ? onToggleBatch(item) : onPaste(item))}
      onContextMenu={(event) => {
        event.preventDefault();
        if (!batchMode) onContextMenu(item);
      }}
    >
      <div className="card-main">
        <div className="card-meta">
          <span className="card-app">
            <SourceIcon path={copy ? copy.source_app_path ?? undefined : item.source_app_path} />
            <span className="card-app-name">{appParts ? <HighlightedParts parts={appParts} /> : appName}</span>
            {item.is_pinned && <span className="card-pin-badge" title={t("pin_top")} aria-label={t("pin_top")}>
              <ArrowUpToLine size={12} />
            </span>}
          </span>
          {!batchMode && (
            <span className="card-actions">
              {onTranslate && (item.content_type === "text" || item.content_type === "rich_text") && (
                <button
                  type="button"
                  className="card-action"
                  title={t("translate")}
                  aria-label={t("translate")}
                  onClick={action(onTranslate)}
                >
                  <Languages size={14} />
                </button>
              )}
              {item.content_type === "image" && (
                <button
                  type="button"
                  className="card-action"
                  title={t("paste_as_text")}
                  aria-label={t("paste_as_text")}
                  onClick={action(onPasteAsText)}
                >
                  <ScanText size={14} />
                </button>
              )}
              {isEditableEntry(item.content_type) && (
                <button type="button" className="card-action" title={t("edit")} aria-label={t("edit")} onClick={action(onEdit)}>
                  <Pencil size={13} />
                </button>
              )}
              <button
                type="button"
                className={`card-action${item.is_pinned ? " is-active" : ""}`}
                title={item.is_pinned ? t("unpin_top") : t("pin_top")}
                aria-label={item.is_pinned ? t("unpin_top") : t("pin_top")}
                aria-pressed={item.is_pinned}
                onClick={action(onTogglePin)}
              >
                <ArrowUpToLine size={14} />
              </button>
              <button type="button" className="card-action is-danger" title={t("delete")} aria-label={t("delete")} onClick={action(onDelete)}>
                <Trash2 size={13} />
              </button>
            </span>
          )}
          <CardAge timestamp={copy?.copied_at ?? (item.created_at || item.timestamp)} />
          {shortcutNumber !== undefined && (
            <kbd className="card-shortcut" aria-hidden="true">⌘{shortcutNumber}</kbd>
          )}
        </div>
        {body}
      </div>
      {batchMode && (
        <span className={`card-check${batchChecked ? " is-on" : ""}`} aria-hidden="true">
          {batchChecked && <Check size={12} strokeWidth={3} />}
        </span>
      )}
    </div>
  );
};

export default memo(ClipboardCard);
