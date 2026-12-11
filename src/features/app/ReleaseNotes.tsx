import { Fragment, type ReactNode } from "react";

const inlinePattern = new RegExp([
  /\\(?<escaped>[!-/:-@[-`{-~])/.source,
  /`(?<code>[^`]+)`(?!`)/.source,
  /\[(?<label>(?:\\.|[^\]\\])+)\]\((?:\\.|[^()\s\\]|\([^()\s]*\))*\)/.source,
  /<(?<url>https?:\/\/[^<>\s]+)>/.source,
  /<(?:\/?[A-Za-z]|[!?])(?:[^<>"']|"[^"]*"|'[^']*')*>/.source,
  /`+|\*{3,}|_{3,}/.source,
  /(?<marker>\*\*|__|\*)/.source,
].join("|"), "g");

function renderInline(text: string): ReactNode[] {
  const matches = [...text.matchAll(inlinePattern)];
  const content: ReactNode[] = [];
  let end = 0;
  for (let index = 0; index < matches.length; index++) {
    const match = matches[index];
    const start = match.index!;
    content.push(text.slice(end, start));
    end = start + match[0].length;
    const { escaped, code, label, url, marker } = match.groups!;

    if (code !== undefined) {
      content.push(<code key={start}>{code}</code>);
    } else if (label !== undefined) {
      content.push(<Fragment key={start}>{renderInline(label)}</Fragment>);
    } else if (marker !== undefined) {
      const closeIndex = matches.findIndex((token, position) => position > index && token.groups?.marker === marker);
      if (closeIndex === -1) {
        content.push(marker);
        continue;
      }
      const close = matches[closeIndex].index!;
      const Emphasis = marker === "*" ? "em" : "strong";
      content.push(<Emphasis key={start}>{renderInline(text.slice(end, close))}</Emphasis>);
      end = close + marker.length;
      index = closeIndex;
    } else {
      content.push(escaped ?? url ?? match[0]);
    }
  }
  content.push(text.slice(end));
  return content;
}

const headingPattern = /^ {0,3}(#{1,6})(?: +|$)(.*)$/;
const listPattern = /^( *)([-*+]|\d{1,9}\.)( +)(\S.*)$/;

function listItem(line: string) {
  const match = listPattern.exec(line);
  if (!match) return null;
  const [, indent, marker, gap, text] = match;
  return { indent: indent.length, contentIndent: indent.length + marker.length + gap.length, marker, text };
}

function renderList(lines: string[], start: number, first: NonNullable<ReturnType<typeof listItem>>): [ReactNode, number] {
  const ordered = first.marker.endsWith(".");
  const List = ordered ? "ol" : "ul";
  const items: ReactNode[] = [];
  let index = start;

  while (index < lines.length) {
    const item = listItem(lines[index]);
    if (!item || item.indent !== first.indent || item.marker.endsWith(".") !== ordered) break;
    const itemIndex = index++;
    const nestedLists: ReactNode[] = [];
    while (index < lines.length) {
      const nested = listItem(lines[index]);
      if (!nested || nested.indent < item.contentIndent) break;
      const [list, next] = renderList(lines, index, nested);
      nestedLists.push(list);
      index = next;
    }
    items.push(<li key={itemIndex}>{renderInline(item.text)}{nestedLists}</li>);
  }
  const startNumber = ordered ? Number.parseInt(first.marker, 10) : undefined;
  return [<List key={start} start={startNumber}>{items}</List>, index];
}

export function ReleaseNotes({ markdown }: { markdown: string }) {
  const lines = markdown.replace(/\t/g, "    ").split(/\r?\n/).map((line) => line.trimEnd());
  const blocks: ReactNode[] = [];
  let index = 0;
  while (index < lines.length) {
    const start = index;
    const line = lines[index++];
    if (!line) continue;

    const heading = headingPattern.exec(line);
    if (heading) {
      const title = heading[2].replace(/(?:^| +)#+$/, "");
      blocks.push(<div key={start} className="update-notes-heading" role="heading" aria-level={heading[1].length}>
        {renderInline(title)}
      </div>);
      continue;
    }

    const item = listItem(line);
    if (item) {
      const [list, next] = renderList(lines, start, item);
      blocks.push(list);
      index = next;
      continue;
    }

    const paragraph = [line.trimStart()];
    while (index < lines.length) {
      const next = lines[index];
      if (!next || headingPattern.test(next) || listItem(next)) break;
      paragraph.push(next.trimStart());
      index++;
    }
    blocks.push(<p key={start}>{renderInline(paragraph.join(" "))}</p>);
  }
  return <>{blocks}</>;
}
