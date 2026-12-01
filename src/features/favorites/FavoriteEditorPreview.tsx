import { FileText, Play } from "lucide-react";
import type { FavoriteItem, Translate } from "../../shared/types";
import { useImageThumbnail, useVideoThumbnail } from "../../shared/hooks/useImageThumbnail";
import { fileName } from "../clipboard/searchHighlight";

type MediaPreview = Pick<FavoriteItem, "content_type" | "paths" | "created_at">;

export const moreFiles = (t: Translate, item: MediaPreview, includeVideo = false) =>
  (item.content_type === "file" || (includeVideo && item.content_type === "video")) && item.paths.length > 1
    ? t("more_files").replace("{count}", String(item.paths.length - 1))
    : null;

/** The media being edited, small, above the title. */
export const FavoriteEditorPreview = ({ item, t, editing = true }: { item: MediaPreview; t: Translate; editing?: boolean }) => {
  const path = item.paths[0] ?? "";
  const image = useImageThumbnail(item.content_type === "image" ? path : null, true, item.created_at);
  const video = useVideoThumbnail(editing && item.content_type === "video" ? path : null, item.created_at);
  const hint = editing && <span className="favorite-editor-media-hint">{t("favorites_edit_media_hint")}</span>;
  if (item.content_type === "image") {
    return (
      <div className="favorite-editor-media">
        {image ? (
          <img className="favorite-editor-thumb" src={image} alt="" draggable={false} />
        ) : (
          <span className="favorite-editor-thumb" />
        )}
        {hint}
      </div>
    );
  }
  const more = moreFiles(t, item, !editing);
  return (
    <div className="favorite-editor-media">
      {item.content_type === "video" ? (
        <span className="favorite-thumb is-video">
          {video && <img src={video} alt="" draggable={false} />}
          <Play size={12} />
        </span>
      ) : (
        <FileText size={18} className="favorite-file-icon" />
      )}
      <span className="favorite-editor-media-meta">
        <span className="favorite-editor-media-name" title={fileName(path)}>
          {fileName(path)}
          {more && ` ${more}`}
        </span>
        {hint}
      </span>
    </div>
  );
};
