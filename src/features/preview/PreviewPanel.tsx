import { memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { ChevronDown, ChevronUp, ImageOff } from "lucide-react";
import type { Translate } from "../../shared/types";
import { originalImageSrc } from "../../shared/hooks/useImageThumbnail";
import { toLocalFilePath } from "../../shared/lib/localImageSrc";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import { HighlightedParts } from "../clipboard/HighlightedParts";
import { fileName, splitMatches, type TextPart } from "../clipboard/searchHighlight";
import { previewContentRequest, usePreviewContent } from "./previewContentRequest";
import { previewText } from "./previewText";
import type { SelectionAction } from "./usePreviewActions";
import { usePreviewSelection } from "./usePreviewSelection";
import type { PreviewEntry } from "./useSpacePreview";

export interface PreviewPanelHandle {
  handleKey: (event: KeyboardEvent) => boolean;
}

interface PreviewItem {
  t: Translate;
  entry: PreviewEntry;
}

interface PreviewPanelProps extends PreviewItem {
  ref?: Ref<PreviewPanelHandle>;
  query?: string;
  onSelection: (action: SelectionAction, text: string) => void;
}

const ImagePreview = ({ t, entry, onLoad }: PreviewItem & { onLoad: () => void }) => {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <div className="preview-message">
        <ImageOff size={20} />
        <span>{t("image_missing")}</span>
      </div>
    );
  }
  return (
    <img
      className="preview-image"
      src={originalImageSrc(entry.content, entry.is_external)}
      alt=""
      draggable={false}
      onLoad={onLoad}
      onError={() => setFailed(true)}
    />
  );
};

const VideoPreview = ({ t, entry }: PreviewItem) => {
  const video = useRef<HTMLVideoElement | null>(null);
  const [failed, setFailed] = useState(false);
  const path = toLocalFilePath(entry.content.split("\n")[0] ?? "");

  useEffect(() => {
    const element = video.current;
    if (!element) return;
    // A key press may not count as permission to start with sound.
    element.play().catch(() => {
      element.muted = true;
      element.play().catch(() => {});
    });
  }, [path]);

  if (!path || failed) {
    return <div className="preview-message">{t("preview_video_failed")}</div>;
  }
  return (
    <video
      ref={video}
      className="preview-video"
      src={convertFileSrc(path)}
      controls
      playsInline
      onError={() => setFailed(true)}
    />
  );
};

const TextBlocks = memo(function TextBlocks({ blocks }: { blocks: TextPart[][] }) {
  if (blocks.length === 1) return <HighlightedParts parts={blocks[0]} />;
  return blocks.map((parts, index) => (
    <span className="preview-block" key={index}><HighlightedParts parts={parts} /></span>
  ));
});

export function PreviewContent({ ref, t, entry, query = "", onSelection, text }: PreviewPanelProps & { text: string | null }) {
  const scroll = useRef<HTMLDivElement>(null);
  const automaticScroll = useRef<number | null>(0);
  const matches = useMemo(() => previewText(text ?? "", query), [text, query]);
  const { count, more, blocks } = matches;
  const [cursor, setCursor] = useState({ matches, index: 0 });
  const index = cursor.matches === matches ? cursor.index : 0;
  const selection = usePreviewSelection(scroll, onSelection);
  const image = entry.content_type === "image";

  const centerMatch = useCallback(() => {
    const panel = scroll.current;
    if (!panel || automaticScroll.current === null) return;
    const mark = panel.querySelector("mark[aria-current]");
    if (!mark) return;
    mark.scrollIntoView({ block: "center" });
    automaticScroll.current = panel.scrollTop;
  }, []);

  useLayoutEffect(() => {
    automaticScroll.current = 0;
    if (scroll.current) scroll.current.scrollTop = 0;
  }, [query]);

  useLayoutEffect(() => {
    const panel = scroll.current;
    if (!panel || !count) return;
    const mark = panel.querySelectorAll(".preview-text mark")[index];
    if (!mark) return;
    mark.setAttribute("aria-current", "true");
    centerMatch();
    // 原生窗口在侧栏挂载之后才扩宽，排版完成后需按新宽度重新定位。
    const observer = new ResizeObserver(centerMatch);
    observer.observe(panel);
    return () => {
      observer.disconnect();
      mark.removeAttribute("aria-current");
    };
  }, [count, index, matches, centerMatch]);

  const move = (step: number) => {
    if (count <= 1) return;
    automaticScroll.current = 0;
    setCursor({ matches, index: (index + step + count) % count });
  };
  useImperativeHandle(ref, () => ({
    handleKey(event) {
      if (!event.metaKey || event.ctrlKey || event.altKey) return false;
      const key = event.key.toLowerCase();
      if (key === "g" && count) {
        move(event.shiftKey ? -1 : 1);
        return true;
      }
      if (event.shiftKey || (key !== "enter" && key !== "c")) return false;
      return selection.apply(key === "enter" ? "paste" : "copy", event.repeat);
    },
  }));

  const previous = t("preview_previous_match");
  const next = t("preview_next_match");
  const files = entry.content_type === "file" ? entry.content.split("\n").filter(Boolean) : [];
  const body = <div className={`preview-text${entry.content_type === "code" ? " is-code" : ""}`}>
    <TextBlocks blocks={blocks} />
  </div>;
  return (
    <div className="side-panel-body preview-panel">
      <div className="panel-title" onMouseDown={startWindowDrag}>
        <h2>{t("preview_title")}</h2>
        {count > 0 && <div className="preview-navigation" onMouseDown={event => event.preventDefault()}>
          <span aria-live="polite">{index + 1}/{more ? t("preview_at_least").replace("{count}", String(count)) : count}</span>
          <button className="icon-button" disabled={count === 1} aria-label={previous} title={`${previous}  ⇧⌘G`}
            onClick={() => move(-1)}><ChevronUp size={16} /></button>
          <button className="icon-button" disabled={count === 1} aria-label={next} title={`${next}  ⌘G`}
            onClick={() => move(1)}><ChevronDown size={16} /></button>
        </div>}
      </div>
      <div className="panel-scroll" ref={scroll} onScroll={event => {
        if (event.currentTarget.scrollTop !== automaticScroll.current) automaticScroll.current = null;
      }}>
        {image && <ImagePreview t={t} entry={entry} onLoad={centerMatch} />}
        {entry.content_type === "video" && <VideoPreview t={t} entry={entry} />}
        {image && text && <section aria-label={t("preview_image_text")}><h3>{t("preview_image_text")}</h3>{body}</section>}
        {files.length > 0 && <ul className="preview-files">
          {files.map((path, index) => (
            <li key={index}>
              <strong><HighlightedParts parts={splitMatches(fileName(path), query)} /></strong>{"\n"}
              <div>{path}</div>{index < files.length - 1 && "\n"}
            </li>
          ))}
        </ul>}
        {isTextEntry(entry.content_type) && (text === null
          ? <div className="preview-message">{t("preview_unavailable")}</div> : body)}
      </div>
      {selection.selected && <div className="preview-actions" onMouseDown={event => event.preventDefault()}>
        <button className="glass-button" title={`${t("preview_copy_selection")}  ⌘C`}
          onClick={() => selection.apply("copy")}>{t("preview_copy_selection")}</button>
        <button className="glass-button is-primary" title={`${t("preview_paste_selection")}  ⌘↩`}
          onClick={() => selection.apply("paste")}>{t("preview_paste_selection")}</button>
      </div>}
    </div>
  );
}

export default function PreviewPanel(props: PreviewPanelProps) {
  const { entry } = props;
  const { id, createdAt } = entryKey(entry);
  const image = entry.content_type === "image";
  const isText = isTextEntry(entry.content_type);
  const read = useCallback(() => image
    ? invoke<string | null>("get_image_preview_text", { id, createdAt })
    : invoke<string>(...previewContentRequest(id, createdAt)), [image, id, createdAt]);
  const text = usePreviewContent(isText ? entry.content || entry.preview : "",
    !entry.favorite && (image || isText) ? read : undefined, image ? id : undefined);
  return <PreviewContent {...props} text={text} />;
}
