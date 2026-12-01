import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { setBounded } from "./boundedCache";

const SOURCE_ICON_CACHE_LIMIT = 200;
const sourceAppIconCache = new Map<string, { icon: string | null; checkedAt: number }>();
const sourceAppIconRequests = new Map<string, Promise<string | null>>();

const normalizeSourceAppPath = (sourceAppPath?: string | null) => {
  const value = sourceAppPath?.trim();
  if (!value) return "";
  return value;
};

export const peekSourceAppIcon = (sourceAppPath?: string | null) => {
  const cacheKey = normalizeSourceAppPath(sourceAppPath);
  if (!cacheKey) return undefined;
  return sourceAppIconCache.get(cacheKey)?.icon;
};

export const getSourceAppIcon = async (sourceAppPath?: string | null): Promise<string | null> => {
  const rawPath = sourceAppPath?.trim();
  const cacheKey = normalizeSourceAppPath(rawPath);
  if (!rawPath || !cacheKey) return null;

  const cached = sourceAppIconCache.get(cacheKey);
  if (cached && performance.now() - cached.checkedAt < 60_000) {
    return cached.icon;
  }

  const pending = sourceAppIconRequests.get(cacheKey);
  if (pending) {
    return pending;
  }

  const request = invoke<string | null>("get_executable_icon", { executablePath: rawPath })
    .then((icon) => {
      const normalizedIcon = icon ? convertFileSrc(icon) : null;
      setBounded(sourceAppIconCache, cacheKey, { icon: normalizedIcon, checkedAt: performance.now() }, SOURCE_ICON_CACHE_LIMIT);
      return normalizedIcon;
    })
    .catch((error) => {
      console.error("Failed to load source app icon:", error);
      return null;
    })
    .finally(() => {
      sourceAppIconRequests.delete(cacheKey);
    });

  sourceAppIconRequests.set(cacheKey, request);
  return request;
};
