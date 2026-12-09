import { useCallback } from "react";
import type { ConfirmDialogState, Translate } from "../../shared/types";
import type { ModalHandoff } from "../../shared/lib/nativeMenu";

export type RequestItemRemoval = (kind: "history" | "pinned" | "favorite", remove: () => void, handoff?: ModalHandoff) => void;

export const useItemRemoval = (t: Translate, openConfirm: (dialog: Omit<ConfirmDialogState, "show">) => void,
  closeConfirm: () => void): RequestItemRemoval => useCallback((kind, remove, handoff) => {
  if (kind === "history") {
    remove();
    return;
  }
  openConfirm({
    title: t("delete"), message: t(kind === "pinned" ? "confirm_delete_pinned" : "confirm_delete_favorite"),
    danger: true, confirmLabel: t("delete"),
    onBlurGuardResult: handoff ? () => handoff.release() : undefined,
    onConfirm: () => { closeConfirm(); remove(); },
  });
}, [closeConfirm, openConfirm, t]);
