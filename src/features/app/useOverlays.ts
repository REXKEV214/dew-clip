import { useCallback, useEffect, useRef, useState } from "react";
import type { ConfirmDialogState, ToastItem, Translate } from "../../shared/types";
import { formatError } from "../../shared/lib/errorMessage";

const CLOSED: ConfirmDialogState = { show: false, title: "", message: "", onConfirm: () => {} };

let nextToastId = 1;
export const toastDuration = (message: string, minimum = 1200) =>
  Math.max(minimum, Math.min(8000, Array.from(message).length * 70));

export const useOverlays = (t: Translate) => {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [confirmDialog, setConfirmDialog] = useState<ConfirmDialogState>(CLOSED);
  const tRef = useRef(t);
  tRef.current = t;
  const [timers] = useState(() => new Set<number>());
  const cancelTimers = useCallback(() => {
    timers.forEach((timer) => window.clearTimeout(timer));
    timers.clear();
  }, [timers]);
  useEffect(() => cancelTimers, [cancelTimers]);

  // Every toast goes through formatError, so raw backend errors are translated,
  // stripped and shortened here.
  const pushToast = useCallback((message: string, duration?: number) => {
    const id = nextToastId++;
    const msg = formatError(message, tRef.current);
    setToasts((prev) => [...prev, { id, msg }]);
    const timer = window.setTimeout(() => {
      timers.delete(timer);
      setToasts((prev) => prev.filter((toast) => toast.id !== id));
    }, toastDuration(msg, duration));
    timers.add(timer);
  }, [timers]);

  // Any click dismisses what is showing. It runs on press, before the click
  // itself, so a toast that click raises (pin, a refused close) still shows.
  const hasToasts = toasts.length > 0;
  useEffect(() => {
    if (!hasToasts) return;
    const dismiss = () => {
      cancelTimers();
      setToasts([]);
    };
    window.addEventListener("pointerdown", dismiss, true);
    return () => window.removeEventListener("pointerdown", dismiss, true);
  }, [cancelTimers, hasToasts]);

  const openConfirm = useCallback((options: Omit<ConfirmDialogState, "show">) => {
    setConfirmDialog({ ...options, show: true });
  }, []);

  const closeConfirm = useCallback(() => {
    setConfirmDialog(CLOSED);
  }, []);

  return { toasts, pushToast, confirmDialog, openConfirm, closeConfirm };
};
