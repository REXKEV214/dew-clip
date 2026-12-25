import { useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { withNativeDialog } from "../../shared/lib/focus";
import { fileName } from "../clipboard/searchHighlight";
import { entryKey, entrySource, isEditableEntry, isTextEntry } from "../../shared/lib/clipboardTypes";
import { showNativeMenu, type ModalHandoff, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";
import type { PasteActionFormat } from "./usePasteActions";
import { joinLinesMenu } from "../edit/joinLinesPaste";
import { getPasteFormatMenuItems } from "./pasteFormatRules";
import { linePasteMenuItems } from "../queue/linePasteMenu";

interface CardContextMenuOptions {
  undoMenuItems: () => NativeMenuItem[];
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  paste: (item: ClipboardEntry, format: PasteActionFormat) => void;
  pasteImageText: (item: ClipboardEntry) => void;
  edit: (item: ClipboardEntry) => void;
  translate?: (item: ClipboardEntry) => void;
  togglePin: (item: ClipboardEntry) => void;
  remove: (item: ClipboardEntry, handoff?: ModalHandoff) => void;
  startBatch: (item: ClipboardEntry) => void;
  addFavorite: (item: ClipboardEntry, headingKey: string, handoff?: ModalHandoff) => boolean;
  addIgnoredApp: (name: string, path: string, toast: string) => void;
  sequentialActive: boolean;
  sequentialFailed: (error: unknown) => void;
}

export const cardActions = (item: ClipboardEntry, { t, edit, translate, togglePin, remove }:
  Pick<CardContextMenuOptions, "t" | "edit" | "translate" | "togglePin" | "remove">): NativeMenuItem[] => {
  const actions: NativeMenuItem[] = [];
  if (isEditableEntry(item.content_type)) actions.push({ text: t("edit"), action: () => edit(item) });
  if (translate && (item.content_type === "text" || item.content_type === "rich_text")) {
    actions.push({ text: t("translate"), action: () => translate(item) });
  }
  actions.push({ text: t(item.is_pinned ? "unpin_top" : "pin_top"), action: () => togglePin(item) });
  actions.push(item.is_pinned
    ? { text: t("delete"), modalAction: handoff => { remove(item, handoff); return true; } }
    : { text: t("delete"), action: () => remove(item) });
  return actions;
};

export function ignoreAppAction(
  item: ClipboardEntry, t: Translate, addIgnoredApp: CardContextMenuOptions["addIgnoredApp"],
): NativeMenuItem {
  const { name, path } = entrySource(item, t);
  return {
    text: t("stop_recording_this_app"),
    enabled: Boolean(path),
    action: path ? () => addIgnoredApp(name, path, t("ignored_apps_added")) : undefined,
  };
}

export const useCardContextMenu = ({
  t, pushToast, undoMenuItems, paste, pasteImageText, edit, translate, togglePin, remove,
  startBatch, addFavorite, addIgnoredApp, sequentialActive, sequentialFailed,
}: CardContextMenuOptions) => {
  // 分享: the system share menu, anchored to the card (right-click menu's last item).
  const shareEntry = useCallback(
    (item: ClipboardEntry) => {
      const card = document.getElementById(`clipboard-item-${item.id}`);
      const anchor = card?.getBoundingClientRect() ?? new DOMRect(0, 0, 0, 0);
      invoke("share_content", {
        ...entryKey(item),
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
    async (item: ClipboardEntry, at?: { x: number; y: number }) => {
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
      const pasteItems: NativeMenuItem[] = [];
      if (isTextEntry(item.content_type)) {
        pasteItems.push({
          text: t("paste_format"),
          children: [
            { text: t("paste_format_original"), action: () => void paste(item, "original") },
            { text: t("paste_format_plain"), action: () => void paste(item, "plain") },
            { text: t("paste_format_markdown"), action: () => void paste(item, "markdown") },
            ...joinLinesMenu(item, t, () => void paste(item, "join")),
            ...await getPasteFormatMenuItems(t, pushToast),
          ],
        });
      } else if (item.content_type === "image") {
        pasteItems.push({ text: t("paste_as_text"), action: () => pasteImageText(item) });
      }
      pasteItems.push(...linePasteMenuItems(item, sequentialActive, t, sequentialFailed));
      pasteItems.push({ text: t("batch_paste"), action: () => startBatch(item) });
      if (sequentialActive) {
        pasteItems.push({
          text: t("sequential_add_to_queue"),
          action: () => void invoke("enqueue_sequential_entry", { entry: entryKey(item) }).catch(sequentialFailed),
        });
      }

      const favoriteKey = isTextEntry(item.content_type) ? "add_favorite_text" : `add_favorite_${item.content_type}`;
      const favorite: NativeMenuItem = {
        text: t(favoriteKey), modalAction: handoff => addFavorite(item, favoriteKey, handoff),
      };
      const files: NativeMenuItem[] = [];
      const paths = ["file", "video", "image"].includes(item.content_type)
        ? item.content.split("\n").filter(Boolean) : [];
      const fileMedia = paths.length > 0 && paths.every(path => path.startsWith("/"));
      if (fileMedia) {
        files.push({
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
        files.push({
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
      if (files.length) files.push({ separator: true });
      const share: NativeMenuItem = { text: t("share"), action: () => shareEntry(item) };
      void showNativeMenu([
        ...undoMenuItems(), open,
        { separator: true }, ...pasteItems,
        { separator: true }, favorite, ...cardActions(item, { t, edit, translate, togglePin, remove }),
        { separator: true }, ...files, ignoreAppAction(item, t, addIgnoredApp), share,
      ], at);
    },
    [addFavorite, addIgnoredApp, edit, paste, pasteImageText, pushToast, remove, sequentialActive,
      sequentialFailed, shareEntry, startBatch, t, togglePin, translate, undoMenuItems]
  );
};
