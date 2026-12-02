import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { setBounded } from "./boundedCache";

const FILE_ICON_CACHE_LIMIT = 300;
const fileIconCache = new Map<string, { icon: string | null; checkedAt: number }>();
const fileIconRequests = new Map<string, Promise<string | null>>();

const normalizeFileIconKey = (filePath?: string | null) => {
  const value = filePath?.trim();
  if (!value) return "";
  return value;
};

export const peekFileIcon = (filePath?: string | null) => {
  const cacheKey = normalizeFileIconKey(filePath);
  if (!cacheKey) return undefined;
  return fileIconCache.get(cacheKey)?.icon;
};

export const getFileIcon = async (filePath?: string | null): Promise<string | null> => {
  const rawPath = filePath?.trim();
  const cacheKey = normalizeFileIconKey(rawPath);
  if (!rawPath || !cacheKey) return null;

  const cached = fileIconCache.get(cacheKey);
  if (cached && performance.now() - cached.checkedAt < 60_000) {
    return cached.icon;
  }

  const pending = fileIconRequests.get(cacheKey);
  if (pending) {
    return pending;
  }

  const request = invoke<string | null>("get_file_icon", { filePath: rawPath })
    .then((icon) => {
      const normalizedIcon = icon ? convertFileSrc(icon) : null;
      setBounded(fileIconCache, cacheKey, { icon: normalizedIcon, checkedAt: performance.now() }, FILE_ICON_CACHE_LIMIT);
      return normalizedIcon;
    })
    .catch((error) => {
      console.error("Failed to load file icon:", error);
      return null;
    })
    .finally(() => {
      fileIconRequests.delete(cacheKey);
    });

  fileIconRequests.set(cacheKey, request);
  return request;
};
