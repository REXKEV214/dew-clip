import { useCallback, useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { textPasteRequest } from "../../shared/lib/clipboardText";
import type { Translate } from "../../shared/types";
import { copyOnlyFailureMessage, type PasteCallbacks } from "../app/usePasteActions";
import type { useSidePanel } from "../app/useSidePanel";
import type { useEntryPreview } from "./useEntryPreview";

export type SelectionAction = "copy" | "paste";

export function selectionRequest(action: SelectionAction, text: string) {
  if (action === "paste") return ["paste_text", textPasteRequest(text)] as const;
  return ["copy_to_clipboard", {
    id: 0, content: text, contentType: "text", paste: false, deleteAfterUse: false,
  }] as const;
}

interface ActionOptions extends PasteCallbacks {
  preview: ReturnType<typeof useEntryPreview>;
  panels: ReturnType<typeof useSidePanel>;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
}

export function usePreviewActions({ preview, panels, t, pushToast, afterPaste, onPasteFailed }: ActionOptions) {
  const pending = useRef<{ collapsed: boolean } | null>(null);
  const restoring = useRef(false);
  const favorite = Boolean(preview.entry?.favorite);
  // 切换或关闭预览后，旧粘贴的结果不能收起或恢复新面板。
  useLayoutEffect(() => {
    pending.current = null;
    restoring.current = false;
  }, [preview.entry?.id, preview.entry?.created_at, favorite]);

  const deferCollapse = useCallback(() => {
    if (!pending.current) return false;
    pending.current.collapsed = true;
    return true;
  }, []);

  const consumeRestore = useCallback(() => {
    const restore = restoring.current;
    restoring.current = false;
    return restore;
  }, []);

  const onSelection = async (action: SelectionAction, text: string) => {
    const [command, args] = selectionRequest(action, text);
    if (action === "copy") {
      try {
        await invoke(command, args);
        pushToast(t("copied_to_clipboard"), 1500);
      } catch (error) {
        pushToast(copyOnlyFailureMessage(error, t), 3000);
      }
      return;
    }
    if (pending.current) return;
    const paste = { collapsed: false };
    pending.current = paste;
    try {
      await invoke(command, args);
      if (pending.current !== paste) return;
    } catch (error) {
      // 原生窗口在向目标应用发送按键前就已收起，失败时重新显示原来的选区。
      if (pending.current === paste && paste.collapsed && preview.panelRef.current) {
        restoring.current = true;
        await panels.restore();
      }
      onPasteFailed(error);
      return;
    } finally {
      if (pending.current === paste) pending.current = null;
    }
    afterPaste();
    if (paste.collapsed) {
      panels.collapsed();
      preview.reset();
    } else if (preview.panelRef.current) {
      preview.close();
    }
  };
  return { onSelection, deferCollapse, consumeRestore };
}
