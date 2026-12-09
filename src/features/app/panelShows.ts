export function blurPanelButtonOnShow(dialogOpen: boolean) {
  const focused = document.activeElement;
  if (!dialogOpen && focused instanceof HTMLButtonElement) focused.blur();
}

export function clearSearchAfterLongHide(hiddenAt: number | null, clear: () => void) {
  if (hiddenAt === null || Date.now() - hiddenAt <= 5 * 60_000) return false;
  clear();
  return true;
}

/** The native shown event can precede WebKit's visibility change. */
export function createPanelShows(
  resume: (show: AbortSignal, reset: boolean) => void,
  pause: () => void,
) {
  let panelHidden = false;
  let pageVisible = false;
  let resetPending = false;
  let resetDone = false;
  let show: AbortController | null = null;
  let frame: number | null = null;
  let disposed = false;

  const cancel = () => {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    show?.abort();
    show = null;
    pause();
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
    shown() {
      if (disposed || resetPending || resetDone) return;
      panelHidden = false;
      resetPending = true;
      pause();
      whenVisible();
    },
    hidden() {
      if (disposed) return;
      panelHidden = true;
      resetPending = false;
      resetDone = false;
      cancel();
    },
    dispose() {
      disposed = true;
      cancel();
    },
  };
}
