import { useEffect, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { setBounded } from "../lib/boundedCache";
import type { EntryKey } from "../lib/clipboardTypes";
import { toLocalFilePath, toTauriLocalImageSrc } from "../lib/localImageSrc";
import { isTauriRuntime } from "../lib/tauriRuntime";

const MAX_RESOLVED = 600;
let cacheRevision = 0;

interface ThumbnailRequest {
  path: string;
  entry?: EntryKey;
}

function thumbnailQueue(limit: number, load: (request: ThumbnailRequest) => Promise<string>) {
  const resolved = new Map<string, string>();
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
        if (job.revision === cacheRevision) {
          setBounded(resolved, key, src, MAX_RESOLVED);
        }
        job.listeners.forEach((receive) => receive(src));
      }).finally(() => {
        pending.delete(key);
        active -= 1;
        startQueued();
      });
    }
  }

  return {
    clear: () => resolved.clear(),
    peek: (key: string) => resolved.get(key),
    subscribe(key: string, request: ThumbnailRequest, revalidate: boolean, receive: (src: string) => void) {
      const cached = resolved.get(key);
      if (cached !== undefined) {
        setBounded(resolved, key, cached, MAX_RESOLVED);
        receive(cached);
        if (!revalidate) return;
      }
      const job = pending.get(key) ?? {
        request, listeners: new Set<(src: string) => void>(), started: false, revision: cacheRevision,
      };
      pending.set(key, job);
      job.listeners.add(receive);
      startQueued();
      return () => {
        job.listeners.delete(receive);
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

export const invalidateThumbnailCache = () => {
  cacheRevision += 1;
  images.clear();
  videos.clear();
};

export const originalImageSrc = (content: string, isExternal?: boolean) =>
  content.startsWith("data:")
    ? content
    : toTauriLocalImageSrc(content) || (isExternal ? convertFileSrc(content) : content);

function useThumbnail(
  queue: ReturnType<typeof thumbnailQueue>, path: string | null, version: number | undefined,
  fallback: string | null, entry?: EntryKey, revalidate = false,
) {
  const id = entry?.id;
  const createdAt = entry?.createdAt;
  const key = path ? JSON.stringify([cacheRevision, path, version, id, createdAt]) : null;
  const [result, setResult] = useState<{ key: string; src: string } | null>(null);
  useEffect(() => {
    if (!path || !key) return;
    const identity = id !== undefined && createdAt !== undefined ? { id, createdAt } : undefined;
    return queue.subscribe(key, { path, entry: identity }, revalidate, (src) => setResult({ key, src }));
  }, [createdAt, id, key, path, queue, revalidate]);

  if (!key) return fallback;
  return result?.key === key ? result.src : queue.peek(key) ?? null;
}

/** A local thumbnail, or null while the first request is pending. */
export const useImageThumbnail = (
  content: string | null,
  isExternal?: boolean,
  version?: number,
  entry?: EntryKey,
  revalidate = false,
): string | null => {
  const path = content && isTauriRuntime() ? toLocalFilePath(content) : null;
  const fallback = content ? originalImageSrc(content, isExternal) : null;
  return useThumbnail(images, path, version, fallback, entry, revalidate);
};

/** Empty string means the system has no video cover; null means still looking. */
export const useVideoThumbnail = (content: string | null, version?: number, entry?: EntryKey): string | null => {
  const path = content && isTauriRuntime() ? toLocalFilePath(content) : null;
  return useThumbnail(videos, path, version, "", entry);
};
