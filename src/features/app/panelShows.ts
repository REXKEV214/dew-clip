import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import type { SidePanelKind } from "../../shared/types";
import type { SearchBoxHandle } from "./SearchBox";
import { hasOpenDialog, isField } from "./useKeyboard";

export function useSearchAfterPanelClose(
  search: RefObject<SearchBoxHandle | null>, panel: SidePanelKind | null, blocked: boolean,
) {
  const previous = useRef(panel);
  useLayoutEffect(() => {
    const closed = previous.current !== null && panel === null;
    previous.current = panel;
    if (!closed || blocked || !document.hasFocus() || document.visibilityState !== "visible" ||
        isField(document.activeElement) || hasOpenDialog()) return;
    search.current?.focus("end");
  }, [panel, blocked, search]);
}

export function useSearchOnShow(
  search: RefObject<SearchBoxHandle | null>, ready: boolean, blocked: boolean, resetSelection: () => void,
  closePreview: () => void,
) {
  const pending = useRef<AbortSignal | null>(null);
  const request = useRef<() => void>(() => {});
  useLayoutEffect(() => {
    const focus = () => {
      const show = pending.current;
      if (!show) return;
      if (show.aborted || blocked || document.visibilityState !== "visible") {
        pending.current = null;
        return;
      }
      // 原生窗口成为键盘窗口后，网页可能晚一帧才收到焦点。
      if (!ready || !document.hasFocus()) return;
      pending.current = null;
      const dialogOpen = hasOpenDialog();
      blurPanelButtonOnShow(dialogOpen);
      if (dialogOpen) return;
      closePreview();
      search.current?.focus("all");
    };
    request.current = focus;
    focus();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [blocked, ready, search, closePreview]);
  return useCallback((show: AbortSignal) => {
    resetSelection();
    pending.current = show;
    request.current();
  }, [resetSelection]);
}

export function blurPanelButtonOnShow(dialogOpen: boolean) {
  const focused = document.activeElement;
  if (!dialogOpen && focused instanceof HTMLButtonElement) focused.blur();
}

export function clearSearchAfterLongHide(hiddenAt: number | null, clear: () => void) {
  if (hiddenAt === null || Date.now() - hiddenAt <= 5 * 60_000) return false;
  clear();
  return true;
}

/** 粘贴后清空搜索和筛选。固定的窗口还开着，等它关闭再清空，方便接着粘贴其他结果。 */
export function createSearchReset(isPinned: () => boolean, clear: () => void) {
  let clearOnHide = false;
  return {
    pasted() {
      if (isPinned()) clearOnHide = true;
      else clear();
    },
    hidden() {
      if (clearOnHide) clear();
      clearOnHide = false;
    },
  };
}

/** The native shown event can precede WebKit's visibility change. */
export function createPanelShows(
  resume: (show: AbortSignal, reset: boolean) => void,
  pause: () => void,
  focusSearch?: (show: AbortSignal) => void,
) {
  let panelHidden = false;
  let pageVisible = false;
  let resetPending = false;
  // 从访达启动时，原生窗口可能在网页订阅显示事件之前就出现。
  let searchPending = true;
  let focusRequested = false;
  let resetDone = false;
  let show: AbortController | null = null;
  let frame: number | null = null;
  let disposed = false;

  const cancel = () => {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    show?.abort();
    show = null;
    focusRequested = false;
    pause();
  };

  const requestFocus = (signal: AbortSignal) => {
    searchPending = false;
    focusRequested = true;
    focusSearch?.(signal);
  };

  const whenVisible = () => {
    if (panelHidden || !pageVisible || frame !== null) return;
    const signal = (show ??= new AbortController()).signal;
    frame = requestAnimationFrame(() => {
      frame = null;
      if (signal.aborted || !pageVisible || document.visibilityState !== "visible") return;
      const reset = resetPending;
      resetPending = false;
      if (reset) resetDone = true;
      resume(signal, reset);
      // 同次显示的迟到事件仍刷新列表，但不能再次全选用户刚输入的文字。
      if (searchPending || (reset && !focusRequested)) requestFocus(signal);
    });
  };

  return {
    visibilityChanged(visible: boolean) {
      if (disposed) return;
      pageVisible = visible;
      if (pageVisible) whenVisible();
      // While awaiting the first visible frame, a hidden notification can still
      // describe the state that preceded this show. A native hide always cancels it.
      else {
        resetDone = false;
        cancel();
      }
    },
    shown(restoringPreview = false) {
      if (disposed || resetPending || resetDone) return;
      panelHidden = false;
      // 粘贴按键发送失败后恢复的是同一次预览，保留搜索、选中项和侧栏。
      resetPending = !restoringPreview;
      resetDone = restoringPreview;
      if (restoringPreview) searchPending = false;
      pause();
      whenVisible();
    },
    searchRequested() {
      if (disposed || panelHidden || resetPending) return;
      if (pageVisible && show) requestFocus(show.signal);
      else {
        searchPending = true;
        whenVisible();
      }
    },
    hidden() {
      if (disposed) return;
      panelHidden = true;
      resetPending = false;
      searchPending = false;
      resetDone = false;
      cancel();
    },
    dispose() {
      disposed = true;
      cancel();
    },
  };
}
