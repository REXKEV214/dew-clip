import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { WindowPinMode } from "../../shared/types";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import type { SettingsStore } from "./useSettings";

const PIN_MODE_KEY = "app.window_pin_mode";

const normalizePinMode = (value?: string): WindowPinMode => value === "normal" ? "normal" : "always_on_top";

export const useWindowPin = (
  { t, values, remember }: SettingsStore,
  pushToast: (message: string, duration?: number) => void,
) => {
  const [isWindowPinned, setIsWindowPinned] = useState(false);
  const pinMode = normalizePinMode(values[PIN_MODE_KEY]);
  const pinModeRef = useRef(pinMode);
  useEffect(() => { pinModeRef.current = pinMode; }, [pinMode]);
  const windowPinnedRef = useRef(isWindowPinned);
  const pinModeChange = useRef(Promise.resolve());
  const updateWindowPinned = useCallback((pinned: boolean) => {
    windowPinnedRef.current = pinned;
    setIsWindowPinned(pinned);
  }, []);

  const pushToastRef = useRef(pushToast);
  pushToastRef.current = pushToast;
  const tRef = useRef(t);
  tRef.current = t;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const subscriptions = [
      listen<boolean>("window-pinned-changed", ({ payload }) => updateWindowPinned(payload)),
      // The wake shortcut tried to hide a window pinned above other apps.
      listen("window-pinned-close-blocked", () => {
        if (pinModeRef.current === "always_on_top") pushToastRef.current(tRef.current("pinned_esc_hint"));
      }),
    ];
    return () => subscriptions.forEach((subscription) => void subscription.then((off) => off()));
  }, [updateWindowPinned]);

  const showPinnedToast = (mode: WindowPinMode) =>
    pushToast(t(mode === "normal" ? "pinned_normal_hint" : "pinned_esc_hint"));

  const togglePinned = () => {
    pinModeChange.current = pinModeChange.current.then(async () => {
      const pinned = !windowPinnedRef.current;
      await invoke("set_window_pinned", { pinned });
      updateWindowPinned(pinned);
      if (pinned) showPinnedToast(pinModeRef.current);
    }).catch((error) => pushToast(t("save_failed") + String(error), 3000));
  };

  const selectPinMode = (mode: WindowPinMode, fromHeader: boolean) => {
    pinModeChange.current = pinModeChange.current.then(async () => {
      const changed = mode !== pinModeRef.current;
      if (changed) {
        await invoke("set_window_pin_mode", { mode });
        pinModeRef.current = mode;
        remember(PIN_MODE_KEY, mode);
      }
      if (!fromHeader) return;
      const shouldPin = !windowPinnedRef.current;
      if (shouldPin) {
        await invoke("set_window_pinned", { pinned: true });
        updateWindowPinned(true);
      }
      if (shouldPin || changed) showPinnedToast(mode);
    }).catch((error) => pushToast(t("save_failed") + String(error), 3000));
  };

  return { isWindowPinned, windowPinnedRef, pinMode, togglePinned, selectPinMode };
};
