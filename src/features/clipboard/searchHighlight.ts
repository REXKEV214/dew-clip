import { setBounded } from "../../shared/lib/boundedCache";

/** A run of card text, marked when it is the searched word. */
export interface TextPart {
  text: string;
  match: boolean;
}

const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const patterns = new Map<string, RegExp>();
const searchPattern = (needle: string) => {
  const cached = patterns.get(needle);
  if (cached) return cached;
  const words = needle.split(/\s+/u).sort((a, b) => b.length - a.length);
  const pattern = new RegExp(words.map(escapeRegExp).join("|"), "giu");
  setBounded(patterns, needle, pattern, 32);
  return pattern;
};

/** 保留原文中的大小写，分别标出各个查询词。 */
export const splitMatches = (text: string, term: string): TextPart[] => searchParts(text, term).parts;

export function searchParts(text: string, term: string, limit = Infinity) {
  const needle = term.trim();
  if (!needle || !text) return { parts: [{ text, match: false }], count: 0, more: false };
  const parts: TextPart[] = [];
  const pattern = searchPattern(needle);
  let last = 0;
  let count = 0;
  let more = false;
  for (const found of text.matchAll(pattern)) {
    if (count === limit) {
      more = true;
      break;
    }
    count++;
    const start = found.index ?? 0;
    if (start > last) parts.push({ text: text.slice(last, start), match: false });
    parts.push({ text: found[0], match: true });
    last = start + found[0].length;
  }
  if (last < text.length) parts.push({ text: text.slice(last), match: false });
  return { parts, count, more };
}

export const hasMatch = (parts: TextPart[]) => parts.some((part) => part.match);

/** Start close to the first hit so it fits in a short card preview. */
export const matchedExcerpt = (text: string, term: string): TextPart[] | null => {
  const needle = term.trim();
  if (!needle) return null;
  const index = text.search(searchPattern(needle));
  if (index < 0) return null;
  const lineStart = index === 0 ? 0 : text.lastIndexOf("\n", index - 1) + 1;
  const start = Math.max(lineStart, index - 24);
  return splitMatches(text.slice(start, index + needle.length + 160), needle);
};

export const fileName = (path: string) => path.trim().replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";

export const findMatchedFilePath = (paths: string[], term: string): { path: string; parts: TextPart[] | null } => {
  for (const path of paths) {
    const parts = splitMatches(fileName(path), term);
    if (hasMatch(parts)) return { path, parts };
  }
  return { path: paths[0] ?? "", parts: null };
};
