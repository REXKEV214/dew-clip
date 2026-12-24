const eastAsian = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\u30fc]/u;
const fullWidth = /[\u3000-\u303f\uff01-\uff60]/u;
const doubleWidth = /[\p{Script=Hangul}\p{Extended_Pictographic}]/u;
const mixedGap = new RegExp(eastAsian.source + " +[a-z0-9]|[a-z0-9] +" + eastAsian.source, "iu");
const sentenceEnd = /[。！？.!?…]["'”’」』）)\]]*$/u;
const bullet = /^(?:[-+*–—]\s|[•‣·・▪▫●○◦◆◇■□▶①-⑳])/u;
const numbered = /^(?:[（(][\d一二三四五六七八九十百]+[）)]|[一二三四五六七八九十百]+[、.．）)]|\d+[、.．）)\s]|[A-Za-z]\)\s)/u;
const letterMarker = /^[A-Za-z]\./;

export function displayWidth(text: string) {
  let width = 0;
  for (const character of text) {
    if (/\p{Mark}/u.test(character)) continue;
    width += eastAsian.test(character) || fullWidth.test(character) || doubleWidth.test(character) ? 2 : 1;
  }
  return width;
}

function isPreformatted(line: string) {
  return line.includes("\t") || line.startsWith("    ") || (line.trim().match(/ {2,}/g)?.length ?? 0) >= 2;
}

// 作者姓名也常以字母和句点开头，只有相邻行的字母连续递增才按选项分行。
function isLetteredItem(text: string, previous: string | undefined, next: string | undefined) {
  if (!letterMarker.test(text)) return false;
  const letter = text.charCodeAt(0);
  const matches = (line: string | undefined, expected: number) => {
    if (!line) return false;
    const visible = line.replace(/\u00ad/g, "").trim();
    return visible.charCodeAt(0) === expected && letterMarker.test(visible);
  };
  return matches(previous, letter - 1) || matches(next, letter + 1);
}

function separator(left: string, right: string, spaceMixed: boolean) {
  if (/[-‐‑\u00ad(“‘]$/u.test(left) || /^[.,;:!?%)”’]/u.test(right)) return "";
  const previous = left.match(/.$/u)?.[0] ?? "";
  const next = right.match(/^./u)?.[0] ?? "";
  if (fullWidth.test(previous) || fullWidth.test(next)) return "";
  if (eastAsian.test(previous) || eastAsian.test(next)) {
    return spaceMixed && /[a-z0-9]/i.test(previous + next) ? " " : "";
  }
  return " ";
}

interface Line {
  text: string;
  ending: string;
  width: number;
  list: boolean;
}

/** 空行、缩进、列表项和预排版行划出独立段落，段内按原始行宽判断哪些是排版断行。 */
function joinParagraph(lines: Line[]) {
  if (lines.length === 1) return lines[0].text + lines[0].ending;
  const widest = lines.reduce((width, line) => Math.max(width, line.width), 0);
  const endsParagraph = (line: Line) => line.width * 3 < widest * 2 && sentenceEnd.test(line.text.trimEnd());
  // 下一段可能比当前段宽得多，只用标题后的这段正文判断标题是否单独成行。
  const heading = lines[0];
  let shortHeading = false;
  if (heading.list || !/[\p{P}\u00ad]$/u.test(heading.text.trimEnd())) {
    const ratio = heading.list ? 2 / 3 : 1 / 3;
    for (let index = 1; index < lines.length; index++) {
      const body = lines[index];
      if (heading.width < body.width * ratio) {
        shortHeading = true;
        break;
      }
      if (endsParagraph(body)) break;
    }
  }
  const spaceMixed = lines.some(line => mixedGap.test(line.text));

  // 合并后段尾短句已接在长行上。只剩句末和小标题时，不能再用合并后的行宽消掉段落边界。
  const hasWrap = lines.some((line, index) => index < lines.length - 1 &&
    !(line === heading && shortHeading) && !sentenceEnd.test(line.text.trimEnd()));
  return lines.map((line, index) => {
    const next = lines[index + 1];
    const left = line.text.trimEnd();
    const hardBreak = !next || !hasWrap || (line === heading && shortHeading) || endsParagraph(line);
    if (hardBreak) return line.text + line.ending;
    next.text = next.text.trimStart();
    return left + separator(left, next.text, spaceMixed);
  }).join("");
}

export function joinWrappedLines(text: string): string {
  const parts = text.split(/(\r\n?|\n)/);
  const output: string[] = [];
  const paragraph: Line[] = [];
  const flush = () => {
    if (paragraph.length) output.push(joinParagraph(paragraph));
    paragraph.length = 0;
  };
  for (let i = 0; i < parts.length; i += 2) {
    const line = parts[i];
    const ending = parts[i + 1] ?? "";
    const visible = line.replace(/\u00ad/g, "").trim();
    if (!visible || /^[-+*]$/.test(visible) || isPreformatted(line)) {
      flush();
      output.push(line, ending);
      continue;
    }
    const list = bullet.test(visible) || numbered.test(visible) || isLetteredItem(visible, parts[i - 2], parts[i + 2]);
    if (list || line.startsWith("　　")) flush();
    paragraph.push({ text: line, ending, width: displayWidth(visible), list });
  }
  flush();
  return output.join("").replace(/\u00ad/g, "");
}
