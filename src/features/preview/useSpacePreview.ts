import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import type { ClipboardEntry, FavoriteItem, SidePanelKind } from "../../shared/types";
import { hasOpenDialog } from "../app/useKeyboard";

/** 松开之前经过此时长即进入按住预览。 */
const HOLD_MS = 250;
const CARD_ID_PREFIX = "clipboard-item-";

export type PreviewEntry = ClipboardEntry & { favorite?: FavoriteItem; fromFavoritesPanel?: boolean };

export const canPreview = (entry: ClipboardEntry) => entry.content_type !== "file" || Boolean(entry.content.trim());

export const panelAfterPreview = (previous: SidePanelKind | null, sequentialActive: boolean) =>
  previous === "favorites" || (previous === "queue" && sequentialActive) ? previous : null;

export const entryIdFromCard = (elementId: string | undefined): number | null => {
  if (!elementId?.startsWith(CARD_ID_PREFIX)) return null;
  const raw = elementId.slice(CARD_ID_PREFIX.length);
  const id = Number(raw);
  return raw && Number.isInteger(id) ? id : null;
};

export function usePreviewPointer() {
  const card = useRef<HTMLElement | null>(null);
  const preferSelection = useCallback(() => { card.current = null; }, []);

  useEffect(() => {
    // 窗口出现或列表滚动会补发 mouseover，只有 mousemove 的屏幕坐标变化才改变预览对象。
    let lastX: number | undefined;
    let lastY: number | undefined;
    const move = (event: MouseEvent) => {
      if (lastX === event.screenX && lastY === event.screenY) return;
      lastX = event.screenX;
      lastY = event.screenY;
      card.current = event.target instanceof Element ? event.target.closest(".card, .favorite-row") : null;
    };
    const leave = (event: MouseEvent) => {
      if (event.relatedTarget instanceof Node && card.current?.contains(event.relatedTarget)) return;
      preferSelection();
    };
    window.addEventListener("mousemove", move, true);
    window.addEventListener("mouseout", leave, true);
    window.addEventListener("blur", preferSelection);
    return () => {
      window.removeEventListener("mousemove", move, true);
      window.removeEventListener("mouseout", leave, true);
      window.removeEventListener("blur", preferSelection);
    };
  }, [preferSelection]);

  const hoveredCard = () => card.current?.isConnected ? card.current : null;
  return { hoveredCard, preferSelection };
}

interface SpacePreviewOptions {
  enabled: boolean;
  onOpen: (entry: PreviewEntry) => void;
  onClose: () => void;
}

/** 轻按切换固定预览，长按松开后恢复原面板。 */
export const useSpacePreview = (options: SpacePreviewOptions) => {
  const ref = useRef(options);
  useLayoutEffect(() => { ref.current = options; });
  const pressed = useRef<PreviewEntry | null>(null);
  const timer = useRef<number | null>(null);
  const cancel = useCallback(() => {
    pressed.current = null;
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  }, []);

  const press = useCallback((entry: PreviewEntry) => {
    if (pressed.current || !canPreview(entry)) return;
    pressed.current = entry;
    timer.current = window.setTimeout(() => {
      timer.current = null;
      if (!ref.current.enabled || hasOpenDialog()) { cancel(); return; }
      ref.current.onOpen(entry);
    }, HOLD_MS);
  }, [cancel]);

  useEffect(() => {
    const blur = () => {
      const holding = pressed.current && timer.current === null;
      cancel();
      if (holding) ref.current.onClose();
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if ((event.code !== "Space" && event.key !== " ") || !pressed.current) return;
      const entry = pressed.current;
      const holding = timer.current === null;
      cancel();
      if (event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      if (holding) ref.current.onClose();
      else if (ref.current.enabled && !hasOpenDialog()) ref.current.onOpen(entry);
    };

    window.addEventListener("keyup", onKeyUp, true);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keyup", onKeyUp, true);
      window.removeEventListener("blur", blur);
      cancel();
    };
  }, [cancel]);

  return { press, cancel };
};
