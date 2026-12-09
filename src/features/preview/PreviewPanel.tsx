import { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { ImageOff } from "lucide-react";
import type { Translate } from "../../shared/types";
import type { PreviewEntry } from "./useSpacePreview";
import { fileName } from "../clipboard/searchHighlight";
import { originalImageSrc } from "../../shared/hooks/useImageThumbnail";
import { toLocalFilePath } from "../../shared/lib/localImageSrc";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { previewContentRequest } from "./previewContentRequest";

interface PreviewPanelProps {
  t: Translate;
  entry: PreviewEntry;
}

const ImagePreview = ({ t, entry }: PreviewPanelProps) => {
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
      onError={() => setFailed(true)}
    />
  );
};

const ImageText = ({ t, entry }: PreviewPanelProps) => {
  const [text, setText] = useState("");
  const { id, createdAt } = entryKey(entry);
  useEffect(() => {
    let active = true;
    invoke<string | null>("get_image_preview_text", { id, createdAt }).then(value => {
      if (active && value) setText(value);
    }).catch(console.error);
    return () => { active = false; };
  }, [id, createdAt]);
  return text && <section aria-label={t("preview_image_text")}><h3>{t("preview_image_text")}</h3><div className="preview-text">{text}</div></section>;
};

const VideoPreview = ({ t, entry }: PreviewPanelProps) => {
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

const TextPreview = ({ t, entry }: PreviewPanelProps) => {
  const { id, createdAt } = entryKey(entry);
  const [text, setText] = useState(entry.content || entry.preview);
  const [unavailable, setUnavailable] = useState(false);

  // The list holds a shortened copy of long entries.
  useEffect(() => {
    let alive = true;
    invoke<string>(...previewContentRequest(id, createdAt))
      .then((full) => {
        if (alive) setText(full);
      })
      .catch(() => {
        if (alive) setUnavailable(true);
      });
    return () => {
      alive = false;
    };
  }, [id, createdAt]);

  if (unavailable) return <div className="preview-message">{t("preview_unavailable")}</div>;
  return <div className={`preview-text${entry.content_type === "code" ? " is-code" : ""}`}>{text}</div>;
};

const PreviewPanel = ({ t, entry }: PreviewPanelProps) => (
  <div className="side-panel-body">
    <div className="panel-title" onMouseDown={startWindowDrag}>
      <h2>{t("preview_title")}</h2>
    </div>
    <div className="panel-scroll">
      {entry.content_type === "image" && <ImagePreview t={t} entry={entry} />}
      {entry.content_type === "video" && <VideoPreview t={t} entry={entry} />}
      {entry.content_type === "image" && !entry.favorite && <ImageText t={t} entry={entry} />}
      {entry.content_type === "file" && <ul className="preview-files">
        {entry.content.split("\n").filter(Boolean).map((path, index) =>
          <li key={index}><strong>{fileName(path)}</strong><div>{path}</div></li>
        )}
      </ul>}
      {!["file", "image", "video"].includes(entry.content_type) && (entry.favorite
        ? <div className={`preview-text${entry.content_type === "code" ? " is-code" : ""}`}>{entry.content}</div>
        : <TextPreview t={t} entry={entry} />)}
    </div>
  </div>
);

export default PreviewPanel;
