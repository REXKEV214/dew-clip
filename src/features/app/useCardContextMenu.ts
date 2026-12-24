import { useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { withNativeDialog } from "../../shared/lib/focus";
import { fileName } from "../clipboard/searchHighlight";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import { showNativeMenu, type ModalHandoff, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";
import type { PasteFormat } from "./usePasteActions";
import { getPasteFormatMenuItems } from "./pasteFormatRules";
import { linePasteMenuItems } from "../queue/linePasteMenu";

interface CardContextMenuOptions {
  undoMenuItems: () => NativeMenuItem[];
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  paste: (item: ClipboardEntry, format: PasteFormat) => void;
  startBatch: (item: ClipboardEntry) => void;
  addFavorite: (item: ClipboardEntry, headingKey: string, handoff?: ModalHandoff) => boolean;
  addIgnoredApp: (name: string, path: string, toast: string) => void;
  sequentialActive: boolean;
  sequentialFailed: (error: unknown) => void;
}

export const useCardContextMenu = ({
  undoMenuItems,
  t, pushToast, paste, startBatch, addFavorite, addIgnoredApp, sequentialActive, sequentialFailed,
}: CardContextMenuOptions) => {
  // 分享: the system share menu, anchored to the card (right-click menu's last item).
  const shareEntry = useCallback(
    (item: ClipboardEntry) => {
      const card = document.getElementById(`clipboard-item-${item.id}`);
      const anchor = card?.getBoundingClientRect() ?? new DOMRect(0, 0, 0, 0);
      invoke("share_content", {
        id: item.id,
        content: item.content,
        contentType: item.content_type,
        anchor: { x: anchor.left, y: anchor.top, width: anchor.width, height: anchor.height },
      }).catch((error) => {
        const text = String(error);
        pushToast(text.includes("file_missing") ? t("file_missing") : t("share_failed") + text, 3000);
      });
    },
    [pushToast, t]
  );

  return useCallback(
    async (item: ClipboardEntry) => {
      // 打开: the entry in its default app (set per type in Settings), first for every type.
      const open: NativeMenuItem = {
        text: t("open"),
        action: () =>
          void invoke("open_content", { ...entryKey(item), content: item.content, contentType: item.content_type }).catch(
            (error) => {
              const text = String(error);
              pushToast(text.includes("file_missing") ? t("file_missing") : t("open_failed") + text, 3000);
            }
          ),
      };
      const batch: NativeMenuItem = { text: t("batch_paste"), action: () => startBatch(item) };
      const favorite = (key: string): NativeMenuItem => ({
        text: t(key), modalAction: (handoff) => addFavorite(item, key, handoff),
      });
      let menu: NativeMenuItem[];
      if (isTextEntry(item.content_type)) {
        menu = [
          {
            text: t("paste_format"),
            children: [
              { text: t("paste_format_original"), action: () => void paste(item, "original") },
              { text: t("paste_format_plain"), action: () => void paste(item, "plain") },
              { text: t("paste_format_markdown"), action: () => void paste(item, "markdown") },
              ...await getPasteFormatMenuItems(t, pushToast),
            ],
          },
          favorite("add_favorite_text"),
          batch,
        ];
      } else if (item.content_type === "image") {
        // 粘贴为文字 lives on the card's own 文 button now.
        menu = [favorite("add_favorite_image"), batch];
      } else if (item.content_type === "video") {
        menu = [favorite("add_favorite_video"), batch];
      } else {
        menu = [favorite("add_favorite_file"), batch];
      }
      const paths = ["file", "video", "image"].includes(item.content_type)
        ? item.content.split("\n").filter(Boolean) : [];
      const fileMedia = paths.length > 0 && paths.every(path => path.startsWith("/"));
      if (fileMedia) {
        menu.push({
          text: t("reveal_files"),
          action: () => void invoke("reveal_local_files", { paths }).catch(error =>
            pushToast(t(String(error).includes("file_missing") ? "file_missing" : "reveal_failed"), 3000)),
        }, {
          text: t("copy_paths"),
          action: () => void invoke("copy_to_clipboard", {
            id: 0, content: paths.join("\n"), contentType: "text", paste: false, deleteAfterUse: false,
          }).then(() => pushToast(t("copied_to_clipboard"))).catch(error => pushToast(t("copy_only_failed") + String(error), 3000)),
        });
      }
      if (item.content_type === "image") {
        menu.push({
          text: t("save_image_as"),
          modalAction: handoff => {
            void withNativeDialog(async () => {
              const extension = /^data:image\/(\w+)/i.exec(item.content)?.[1] ?? "png";
              const defaultPath = fileMedia ? fileName(item.content) : `DewClip.${extension}`;
              const target = await save({ title: t("save_image_as"), defaultPath });
              if (target) await invoke("save_history_image", { ...entryKey(item), target });
            }).finally(() => handoff?.release()).catch(error =>
              pushToast(t(String(error).includes("file_missing") ? "file_missing" : "image_export_failed"), 3000));
            return true;
          },
        });
      }
      menu.push(...linePasteMenuItems(item, sequentialActive, t, sequentialFailed));
      if (sequentialActive) {
        menu.push({
          text: t("sequential_add_to_queue"),
          action: () => void invoke("enqueue_sequential_entry", { entry: entryKey(item) }).catch(sequentialFailed),
        });
      }
      const share: NativeMenuItem = { text: t("share"), action: () => shareEntry(item) };
      const path = item.source_app_path?.trim();
      const ignoreApp: NativeMenuItem = {
        text: t("stop_recording_this_app"),
        enabled: Boolean(path),
        action: path ? () => addIgnoredApp(item.source_app, path, t("ignored_apps_added")) : undefined,
      };
      void showNativeMenu([...undoMenuItems(), open, ...menu, ignoreApp, share]);
    },
    [addFavorite, addIgnoredApp, paste, pushToast, sequentialActive, sequentialFailed, shareEntry, startBatch, t, undoMenuItems]
  );
};
