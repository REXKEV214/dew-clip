import { useEffect, useRef } from "react";
import type { ClipboardEntry, SidePanelKind } from "../../shared/types";
import { hasOpenDialog, isField } from "../app/useKeyboard";

/** 松开之前经过此时长即进入按住预览。 */
const HOLD_MS = 250;
const CARD_ID_PREFIX = "clipboard-item-";

export type PreviewEntry = ClipboardEntry & { favorite?: boolean };

export const canPreview = (entry: ClipboardEntry) => entry.content_type !== "file" || Boolean(entry.content.trim());

export const panelAfterPreview = (previous: SidePanelKind | null, sequentialActive: boolean) =>
  previous === "favorites" || (previous === "queue" && sequentialActive) ? previous : null;

export const entryIdFromCard = (elementId: string | undefined): number | null => {
  if (!elementId?.startsWith(CARD_ID_PREFIX)) return null;
  const raw = elementId.slice(CARD_ID_PREFIX.length);
  const id = Number(raw);
  return raw && Number.isInteger(id) ? id : null;
};

interface SpacePreviewOptions {
  enabled: boolean;
  items: ClipboardEntry[];
  selectedIndex: number | null;
  open?: boolean;
  favoriteAtFocus?: () => PreviewEntry | null | undefined;
  onOpen: (entry: PreviewEntry) => void;
  onClose: () => void;
}

/** The card under the mouse, or else the one picked with the arrow keys. */
const pickEntry = ({ items, selectedIndex, favoriteAtFocus }: SpacePreviewOptions) => {
  const favorite = favoriteAtFocus?.();
  if (favorite !== undefined) return favorite;
  const hovered = entryIdFromCard(document.querySelector<HTMLElement>(".card:hover")?.id);
  if (hovered !== null) return items.find((item) => item.id === hovered) ?? null;
  return selectedIndex === null ? null : items[selectedIndex] ?? null;
};

/** 轻按切换固定预览，长按松开后恢复原面板。 */
export const useSpacePreview = (options: SpacePreviewOptions) => {
  const ref = useRef(options);
  const cancelRef = useRef<() => void>(() => {});
  ref.current = options;

  useEffect(() => {
    let timer: number | null = null;
    let pressed: PreviewEntry | null = null;
    let previewing = false;

    const cancel = () => {
      pressed = null;
      if (timer !== null) {
        window.clearTimeout(timer);
        timer = null;
      }
      previewing = false;
    };
    cancelRef.current = cancel;
    const release = () => {
      const wasPreviewing = previewing;
      cancel();
      if (wasPreviewing) ref.current.onClose();
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== "Space" || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (event.repeat) {
        if (pressed) event.preventDefault();
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      if (event.target instanceof Element && event.target.closest(
        "button, a[href], summary, video[controls], audio[controls], [role='button'], [role='tab'], " +
        "[role='link'], [role='checkbox'], [role='switch'], [role='radio'], [role='option'], [role='menuitem'], [role='slider']"
      )) return;
      if (!ref.current.enabled || isField(event.target) || hasOpenDialog()) return;

      // Space would also scroll the list.
      if (pressed) return;
      if (ref.current.open) {
        event.preventDefault();
        ref.current.onClose();
        return;
      }
      const entry = pickEntry(ref.current);
      if (!entry || !canPreview(entry)) return;
      event.preventDefault();
      pressed = entry;
      timer = window.setTimeout(() => {
        timer = null;
        if (!ref.current.enabled || hasOpenDialog()) { cancel(); return; }
        previewing = true;
        ref.current.onOpen(entry);
      }, HOLD_MS);
    };

    const onKeyUp = (event: KeyboardEvent) => {
      if (event.code !== "Space" || !pressed) return;
      event.preventDefault();
      const tapped = !previewing ? pressed : null;
      release();
      if (tapped && ref.current.enabled && !hasOpenDialog()) ref.current.onOpen(tapped);
    };

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onKeyUp, true);
    // The key-up goes to whatever took the focus.
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onKeyUp, true);
      window.removeEventListener("blur", release);
      release();
    };
  }, []);
  return cancelRef;
};
