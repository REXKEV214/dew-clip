import { searchParts, type TextPart } from "../clipboard/searchHighlight";

const MATCH_LIMIT = 500;
const BLOCK_SIZE = 16_384;

// 超长正文分块排版。优先沿用原换行，单行文字避开代理对和高亮词。
function blockEnd(text: string, start: number) {
  const end = start + BLOCK_SIZE;
  const tail = text.slice(end - BLOCK_SIZE / 2, end);
  const newline = tail.lastIndexOf("\n");
  if (newline !== -1) return end - tail.length + newline + 1;
  const space = tail.lastIndexOf(" ");
  if (space !== -1) return end - tail.length + space + 1;
  return /[\uD800-\uDBFF\r]/u.test(text[end - 1]) ? end + 1 : end;
}

export function previewText(text: string, query: string) {
  const { parts, count, more } = searchParts(text, query, MATCH_LIMIT);
  if (text.length <= BLOCK_SIZE * 2) return { blocks: [parts], count, more };

  const blocks: TextPart[][] = [];
  let block: TextPart[] = [];
  let length = 0;
  for (const part of parts) {
    let start = 0;
    while (!part.match && part.text.length - start > BLOCK_SIZE) {
      const end = blockEnd(part.text, start);
      block.push({ text: part.text.slice(start, end), match: false });
      blocks.push(block);
      block = [];
      length = 0;
      start = end;
    }
    if (start === part.text.length) continue;
    block.push(start ? { text: part.text.slice(start), match: false } : part);
    length += part.text.length - start;
    if (length >= BLOCK_SIZE) {
      blocks.push(block);
      block = [];
      length = 0;
    }
  }
  if (block.length) blocks.push(block);
  return { blocks, count, more };
}
