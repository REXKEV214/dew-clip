import { useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { entryKey, isTextEntry } from "../../shared/lib/clipboardTypes";
import { showNativeMenu, type ModalHandoff, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";
import type { PasteFormat } from "./usePasteActions";

interface CardContextMenuOptions {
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
    (item: ClipboardEntry) => {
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
      void showNativeMenu([open, ...menu, ignoreApp, share]);
    },
    [addFavorite, addIgnoredApp, paste, pushToast, sequentialActive, sequentialFailed, shareEntry, startBatch, t]
  );
};
