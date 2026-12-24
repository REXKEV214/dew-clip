import { useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { FavoriteItem, Translate } from "../../shared/types";
import { isEditableEntry } from "../../shared/lib/clipboardTypes";
import { showNativeMenu, type ModalHandoff, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { RequestItemRemoval } from "../app/useItemRemoval";
import { copyOnlyFailureMessage } from "../app/usePasteActions";

interface FavoriteActions {
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  onPasteFailed: (error: unknown) => void;
  requestRemoval: RequestItemRemoval;
  editItem: (item: FavoriteItem) => void;
}

export const useFavoriteActions = ({ t, pushToast, onPasteFailed, requestRemoval, editItem }: FavoriteActions) => useMemo(() => {
  const pasteItem = (item: FavoriteItem, plain = false, copyOnly = false) =>
    void invoke("paste_favorite", { id: item.id, createdAt: item.created_at, plain, copyOnly })
      .then(() => { if (copyOnly) pushToast(t("copied_to_clipboard")); })
      .catch(error => {
        if (String(error).includes("favorite_changed")) pushToast(t("favorite_item_changed"), 3000);
        else if (copyOnly) pushToast(copyOnlyFailureMessage(error, t), 3000);
        else onPasteFailed(error);
      });

  const deleteItem = (item: FavoriteItem, handoff?: ModalHandoff) => requestRemoval("favorite", () => {
    void invoke("delete_favorite", { id: item.id, createdAt: item.created_at }).catch(error =>
      pushToast(String(error).includes("favorite_changed") ? t("favorite_item_changed") : t("delete_failed") + String(error), 3000));
  }, handoff);

  const menuFor = (item: FavoriteItem, at?: { x: number; y: number }) => {
    const menu: NativeMenuItem[] = [{ text: t("paste_action"), action: () => pasteItem(item) }];
    if (isEditableEntry(item.content_type)) menu.push({ text: t("paste_plain_action"), action: () => pasteItem(item, true) });
    menu.push({ text: t("copy_action"), action: () => pasteItem(item, false, true) },
      { text: t("edit"), action: () => editItem(item) });
    if (item.paths.length || item.content_type === "url") {
      menu.push({ text: t("open"), action: () => void invoke("open_content", {
        id: 0, contentType: item.content_type, content: item.paths.length ? item.paths.join("\n") : item.content,
      }).catch(error => pushToast(t("open_failed") + String(error), 3000)) });
    }
    if (item.paths.length) menu.push({ text: t("reveal_files"), action: () =>
      void invoke("reveal_local_files", { paths: item.paths }).catch(error =>
        pushToast(t(String(error).includes("file_missing") ? "file_missing" : "reveal_failed"), 3000)) });
    menu.push({ text: t("delete"), modalAction: handoff => { deleteItem(item, handoff); return true; } });
    void showNativeMenu(menu, at);
  };

  return { pasteItem, deleteItem, menuFor };
}, [editItem, onPasteFailed, pushToast, requestRemoval, t]);
