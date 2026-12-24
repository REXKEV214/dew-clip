import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";

export const previewContentRequest = (id: number, createdAt: number) =>
  ["get_clipboard_content", { id, createdAt }] as const;

type ReadText = () => Promise<string | null>;

export function usePreviewContent(initial: string, read?: ReadText, imageId?: number) {
  const [loaded, setLoaded] = useState<{ read: ReadText; text: string | null }>();

  useEffect(() => {
    if (!read) return;
    let active = true;
    let revision = 0;
    const refresh = async () => {
      if (!active) return;
      const request = ++revision;
      try {
        const text = await read();
        if (active && request === revision) setLoaded({ read, text: text ?? "" });
      } catch (error) {
        if (!active || request !== revision) return;
        if (imageId !== undefined) console.error(error);
        else setLoaded({ read, text: null });
      }
    };

    // 图片识别可能在预览打开后才写入。先订阅再读，避免漏掉两者之间的完成通知。
    const subscription = imageId !== undefined && isTauriRuntime()
      ? listen<number>("clipboard-ocr-ready", ({ payload }) => { if (payload === imageId) void refresh(); }).catch(console.error)
      : null;
    if (subscription) void subscription.then(refresh);
    else void refresh();
    return () => {
      active = false;
      void subscription?.then(off => off?.());
    };
  }, [read, imageId]);

  return loaded && loaded.read === read ? loaded.text : initial;
}
