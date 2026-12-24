import { useEffect, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { setBounded } from "../lib/boundedCache";
import type { EntryKey } from "../lib/clipboardTypes";
import { toLocalFilePath, toTauriLocalImageSrc } from "../lib/localImageSrc";
import { isTauriRuntime } from "../lib/tauriRuntime";

const MAX_RESOLVED = 600;
// External files can change on disk while their history entry stays the same.
const EXTERNAL_MAX_AGE_MS = 60_000;
let cacheRevision = 0;

interface ThumbnailRequest {
  path: string;
  entry?: EntryKey;
}

export function thumbnailQueue(limit: number, load: (request: ThumbnailRequest) => Promise<string>, capacity = MAX_RESOLVED) {
  const resolved = new Map<string, { src: string; checkedAt: number }>();
  const pending = new Map<string, {
    request: ThumbnailRequest;
    listeners: Set<(src: string) => void>;
    started: boolean;
    revision: number;
  }>();
  let active = 0;

  function startQueued() {
    for (const [key, job] of pending) {
      if (active >= limit) break;
      if (job.started) continue;
      job.started = true;
      active += 1;
      void load(job.request).then((src) => {
        if (job.revision !== cacheRevision) return;
        setBounded(resolved, key, { src, checkedAt: performance.now() }, capacity);
        job.listeners.forEach((receive) => receive(src));
      }).catch(console.error).finally(() => {
        pending.delete(key);
        active -= 1;
        startQueued();
      });
    }
  }

  return {
    clear: () => resolved.clear(),
    peek: (key: string) => resolved.get(key)?.src,
    subscribe(key: string, request: ThumbnailRequest, rendered: string | undefined, receive: (src: string) => void, maxAge = Infinity) {
      const cached = resolved.get(key);
      if (cached !== undefined) {
        setBounded(resolved, key, cached, capacity);
        if (cached.src !== rendered) receive(cached.src);
        if (performance.now() - cached.checkedAt < maxAge) return;
      }
      const job = pending.get(key) ?? {
        request, listeners: new Set<(src: string) => void>(), started: false, revision: cacheRevision,
      };
      pending.set(key, job);
      const changed = (src: string) => { if (src !== (cached?.src ?? rendered)) receive(src); };
      job.listeners.add(changed);
      startQueued();
      return () => {
        job.listeners.delete(changed);
        if (!job.started && job.listeners.size === 0) pending.delete(key);
      };
    },
  };
}

const images = thumbnailQueue(2, ({ path, entry }) =>
  invoke<{ path: string; revision: string }>("get_image_thumbnail", { path, entry })
    .then((thumbnail) => `${convertFileSrc(thumbnail.path)}?rev=${thumbnail.revision}`)
    .catch(() => convertFileSrc(path))
);

const videos = thumbnailQueue(1, ({ path, entry }) =>
  invoke<string>("get_video_thumbnail", { path, entry }).then((thumbPath) => convertFileSrc(thumbPath)).catch(() => "")
);

const iconUrl = (path: string | null) => path ? convertFileSrc(path) : "";
const icons = {
  app: thumbnailQueue(2, ({ path }) =>
    invoke<string | null>("get_executable_icon", { executablePath: path }).then(iconUrl), 200),
  file: thumbnailQueue(2, ({ path }) =>
    invoke<string | null>("get_file_icon", { filePath: path }).then(iconUrl), 300),
};

export const useNativeIcon = (kind: keyof typeof icons, path?: string) =>
  useThumbnail(icons[kind], isTauriRuntime() ? path?.trim() || null : null, undefined, null, undefined, EXTERNAL_MAX_AGE_MS);

export const invalidateThumbnailCache = () => {
  cacheRevision += 1;
  images.clear();
  videos.clear();
  icons.app.clear();
  icons.file.clear();
};

export const originalImageSrc = (content: string, isExternal?: boolean) =>
  content.startsWith("data:")
    ? content
    : toTauriLocalImageSrc(content) || (isExternal ? convertFileSrc(content) : content);

export function useThumbnail(
  queue: ReturnType<typeof thumbnailQueue>, path: string | null, version: number | undefined,
  fallback: string | null, entry?: EntryKey, maxAge?: number,
) {
  const id = entry?.id;
  const createdAt = entry?.createdAt;
  const key = path ? JSON.stringify([cacheRevision, path, version, id, createdAt]) : null;
  const [result, setResult] = useState<{ key: string; src: string } | null>(null);
  const cached = key ? queue.peek(key) : undefined;
  useEffect(() => {
    if (!path || !key) return;
    const identity = id !== undefined && createdAt !== undefined ? { id, createdAt } : undefined;
    return queue.subscribe(key, { path, entry: identity }, cached, (src) => setResult({ key, src }), maxAge);
  }, [cached, createdAt, id, key, maxAge, path, queue]);

  if (!key) return fallback;
  return cached ?? (result?.key === key ? result.src : null);
}

/** A local thumbnail, or null while the first request is pending. */
export const useImageThumbnail = (
  content: string | null,
  isExternal?: boolean,
  version?: number,
  entry?: EntryKey,
  mutable = false,
): string | null => {
  const path = content && isTauriRuntime() ? toLocalFilePath(content) : null;
  const fallback = content ? originalImageSrc(content, isExternal) : null;
  return useThumbnail(images, path, version, fallback, entry, mutable ? EXTERNAL_MAX_AGE_MS : undefined);
};

/** Empty string means the system has no video cover; null means still looking. */
export const useVideoThumbnail = (content: string | null, version?: number, entry?: EntryKey): string | null => {
  const path = content && isTauriRuntime() ? toLocalFilePath(content) : null;
  return useThumbnail(videos, path, version, "", entry);
};
