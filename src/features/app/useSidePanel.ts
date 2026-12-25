import { startTransition, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { SidePanelKind } from "../../shared/types";
import { focusClipboardWindow } from "../../shared/lib/focus";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";

/** 批量粘贴 widens the list a little, for the tick circles. */
const BATCH_LIST_GROWTH = 40;
/** Wider than the list: a preview has to show more than the card did. */
const PREVIEW_WIDTH_RATIO = 1.5;

export interface SidePanelState {
  kind: SidePanelKind | null;
  /** Width of the list column while a panel is open, in px. */
  listWidth: number | null;
}

const CLOSED: SidePanelState = { kind: null, listWidth: null };
/** Fallback if no resize arrives: longer than the native shrink animation. */
const CLOSE_SETTLE_MAX_MS = 600;

/**
 * 常用, 编辑, 批量粘贴 and 预览 share the area the window grows into on the right.
 * Only one is open at a time. The native side (set_side_panel) keeps the
 * window on screen and restores it, and collapses it whenever it hides.
 */
export const useSidePanel = () => {
  const [panel, setPanel] = useState<SidePanelState>(CLOSED);
  const requestedKind = useRef<SidePanelKind | null>(null);
  const underPreview = useRef<SidePanelKind | null>(null);
  const baseWidthRef = useRef<number | null>(null);
  /** Ends a close that is still waiting for the window to shrink. */
  const settleRef = useRef<(() => void) | null>(null);
  const closingWidthRef = useRef<number | null>(null);

  const open = useCallback((kind: SidePanelKind) => {
    if (kind === "preview" && requestedKind.current !== "preview") underPreview.current = requestedKind.current;
    requestedKind.current = kind;
    // Reopened mid-shrink: the window's width right now is neither size.
    const shrinkingFrom = settleRef.current ? closingWidthRef.current : null;
    settleRef.current?.();
    const baseWidth = baseWidthRef.current ?? shrinkingFrom ?? window.innerWidth;
    baseWidthRef.current = baseWidth;
    const growth = kind === "batch" ? BATCH_LIST_GROWTH : 0;
    startTransition(() => setPanel({ kind, listWidth: baseWidth + growth }));
  }, []);

  // A cold panel may suspend. Grow the native window only after its content commits.
  useLayoutEffect(() => {
    if (!panel.kind || panel.listWidth === null || !isTauriRuntime()) return;
    const extra = panel.kind === "preview" ? Math.round(panel.listWidth * PREVIEW_WIDTH_RATIO) : panel.listWidth;
    void invoke<number>("set_side_panel", { extra }).catch(console.error);
  }, [panel]);

  const close = useCallback(async () => {
    requestedKind.current = null;
    settleRef.current?.();
    const baseWidth = baseWidthRef.current;
    baseWidthRef.current = null;
    if (!isTauriRuntime() || baseWidth === null) {
      setPanel(CLOSED);
      if (isTauriRuntime()) await invoke("set_side_panel", { extra: null }).catch(console.error);
      return;
    }
    // The window shrinks back with an animation. Letting the list fill the
    // still-wide window first made it stretch and snap back (the flash), so
    // it keeps its width until the window is narrow again.
    setPanel({ kind: null, listWidth: baseWidth });
    closingWidthRef.current = baseWidth;
    let timer: number | null = null;
    const finish = () => {
      window.removeEventListener("resize", onResize);
      if (timer !== null) window.clearTimeout(timer);
      settleRef.current = null;
      setPanel((current) => (current.kind === null ? CLOSED : current));
    };
    const onResize = () => {
      if (window.innerWidth <= baseWidth + 1) finish();
    };
    window.addEventListener("resize", onResize);
    settleRef.current = finish;
    await invoke("set_side_panel", { extra: null }).catch(console.error);
    if (settleRef.current !== finish) return;
    if (window.innerWidth <= baseWidth + 1) finish();
    else timer = window.setTimeout(finish, CLOSE_SETTLE_MAX_MS);
  }, []);

  const collapsed = useCallback(() => {
    requestedKind.current = null;
    settleRef.current?.();
    baseWidthRef.current = null;
    setPanel(CLOSED);
  }, []);

  // 粘贴时原生窗口已缩回列表宽度，失败后要再展开侧栏并保留已挂载的编辑框。
  const restore = useCallback(async () => {
    const kind = requestedKind.current;
    if (!kind) return;
    if (isTauriRuntime()) await focusClipboardWindow().catch(console.error);
    if (requestedKind.current === kind) open(kind);
  }, [open]);

  useEffect(() => () => settleRef.current?.(), []);

  const closePreview = useCallback((previous: SidePanelKind | null) => {
    // A cold preview can still be loading when the user releases Space.
    if (requestedKind.current !== "preview") return;
    if (previous) open(previous);
    else void close();
  }, [open, close]);

  const favoritesMounted = panel.kind === "favorites" || (panel.kind === "preview" && underPreview.current === "favorites");
  return { panel, requestedKind, open, close, collapsed, restore, closePreview, underPreview, favoritesMounted };
};
