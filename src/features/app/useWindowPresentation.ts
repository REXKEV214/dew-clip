import { useEffect, useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";

const WINDOW_SIZE_SAVE_DELAY_MS = 500;

export function useWindowPresentation(ready: boolean, resizingPanel: boolean, glassLevel: number) {
  const [nativeGlass, setNativeGlass] = useState(true);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    void invoke<boolean>("supports_liquid_glass").then(setNativeGlass).catch(console.error);
  }, []);

  useEffect(() => {
    // 展开侧栏时的临时宽度不能用作下次打开主窗口的宽度。
    if (!ready || resizingPanel || !isTauriRuntime()) return;
    let timer: number | undefined;
    const saveSize = () => {
      const width = String(Math.round(window.innerWidth));
      const height = String(Math.round(window.innerHeight));
      void invoke("save_setting", { key: "app.window_logical_width", value: width }).catch(console.error);
      void invoke("save_setting", { key: "app.window_logical_height", value: height }).catch(console.error);
    };
    const onResize = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(saveSize, WINDOW_SIZE_SAVE_DELAY_MS);
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("resize", onResize);
    };
  }, [ready, resizingPanel]);

  return {
    "--glass-level": glassLevel / 100,
    "--frosted-tint": nativeGlass ? 0 : (glassLevel / 100) * 0.72,
  } as CSSProperties;
}
