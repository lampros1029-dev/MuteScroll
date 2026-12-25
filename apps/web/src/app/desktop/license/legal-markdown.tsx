import type { ReactNode } from "react";

/**
 * A small renderer for the subset of Markdown the desktop EULA uses, so the page needs no
 * dependency and no raw HTML. Every piece of text becomes a React text node; links are kept only
 * for in-page anchors and https addresses.
 *
 * Blocks are separated by blank lines:
 *   `# Title` and `## Title`   headings, with GitHub-style ids so `[x](#distribution-license)` works
 *   `> text`                   a quote
 *   `- item` (indented lines continue it)   a list
 *   other lines                a paragraph; its lines are joined with spaces
 * The EULA's own preamble, before the first heading, is plain text: there a short first line with no
 * closing punctuation ("Trademark notice") is that block's title.
 * Inline: `***x***`, `**x**`, `` `x` ``, `<https://…>`, `[text](#anchor or https://…)`, bare https://… .
 */

export type LegalBlock =
  | { readonly kind: "heading"; readonly level: 1 | 2; readonly text: string; readonly id: string }
  | { readonly kind: "title"; readonly text: string }
  | { readonly kind: "paragraph"; readonly text: string }
  | { readonly kind: "quote"; readonly text: string }
  | { readonly kind: "list"; readonly items: readonly string[] };

const HEADING = /^(#{1,2})\s+(.+)$/;
const LIST_ITEM = /^-\s+/;
const TITLE_MAX = 40;

/** GitHub's heading anchors: lower case, punctuation dropped, spaces to hyphens. */
export function headingId(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s-]/gu, "")
    .trim()
    .replace(/\s/g, "-");
}

function joinLines(lines: readonly string[]): string {
  return lines.map((line) => line.trim()).join(" ");
}

function isTitleLine(line: string): boolean {
  const text = line.trim();
  return text.length > 0 && text.length <= TITLE_MAX && !/[.,:;!?)]$/.test(text) && !LIST_ITEM.test(text);
}

function listItems(lines: readonly string[]): string[] {
  const items: string[][] = [];
  for (const line of lines) {
    if (LIST_ITEM.test(line)) items.push([line.replace(LIST_ITEM, "")]);
    else items.at(-1)?.push(line);
  }
  return items.map(joinLines);
}

export function parseLegalMarkdown(source: string): LegalBlock[] {
  const blocks: LegalBlock[] = [];
  let preamble = true;
  const chunks = source
    .replace(/\r\n/g, "\n")
    .split(/\n[ \t]*\n/)
    .map((chunk) => chunk.split("\n").map((line) => line.trimEnd()).filter((line) => line.trim() !== ""))
    .filter((lines) => lines.length > 0);

  for (const chunk of chunks) {
    let lines = chunk;
    const first = lines[0] ?? "";
    const heading = lines.length === 1 ? HEADING.exec(first) : null;
    if (heading !== null) {
      preamble = false;
      const text = heading[2]?.trim() ?? "";
      blocks.push({ kind: "heading", level: heading[1] === "#" ? 1 : 2, text, id: headingId(text) });
      continue;
    }
    if (preamble && lines.length > 1 && isTitleLine(first)) {
      blocks.push({ kind: "title", text: first.trim() });
      lines = lines.slice(1);
    }
    if (lines.every((line) => line.startsWith(">"))) {
      blocks.push({ kind: "quote", text: joinLines(lines.map((line) => line.replace(/^>\s?/, ""))) });
    } else if (LIST_ITEM.test(lines[0] ?? "")) {
      blocks.push({ kind: "list", items: listItems(lines) });
    } else {
      blocks.push({ kind: "paragraph", text: joinLines(lines) });
    }
  }
  return blocks;
}

const INLINE =
  /\*\*\*(.+?)\*\*\*|\*\*(.+?)\*\*|`([^`]+)`|<(https:\/\/[^\s<>]+)>|\[([^\]]+)\]\(([^)\s]+)\)|(https:\/\/[^\s<>()]+)/g;

/** Only in-page anchors and https addresses become links. */
function safeHref(href: string): string | null {
  if (/^#[\p{L}\p{N}-]+$/u.test(href)) return href;
  try {
    return new URL(href).protocol === "https:" ? href : null;
  } catch {
    return null;
  }
}

function link(href: string, text: string, key: string): ReactNode {
  const safe = safeHref(href);
  return safe === null ? text : (
    <a key={key} href={safe}>
      {text}
    </a>
  );
}

export function renderInline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(INLINE)) {
    const index = match.index;
    if (index > last) out.push(text.slice(last, index));
    const key = `i${index}`;
    const [whole, strongEm, strong, code, angle, linkText, linkHref, bare] = match;
    if (strongEm !== undefined) {
      out.push(
        <strong key={key}>
          <em>{strongEm}</em>
        </strong>,
      );
    } else if (strong !== undefined) {
      out.push(<strong key={key}>{strong}</strong>);
    } else if (code !== undefined) {
      out.push(<code key={key}>{code}</code>);
    } else if (angle !== undefined) {
      out.push(link(angle, angle, key));
    } else if (linkText !== undefined && linkHref !== undefined) {
      out.push(link(linkHref, linkText, key));
    } else if (bare !== undefined) {
      // A sentence may end right after an address: keep its full stop out of the link.
      const url = bare.replace(/[.,;:]+$/, "");
      out.push(link(url, url, key));
      if (url.length < bare.length) out.push(bare.slice(url.length));
    } else {
      out.push(whole);
    }
    last = index + whole.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

export function LegalMarkdown({ blocks }: { readonly blocks: readonly LegalBlock[] }) {
  return (
    <>
      {blocks.map((block, index) => {
        const key = `b${index}`;
        switch (block.kind) {
          case "heading":
            return block.level === 1 ? (
              <h2 key={key} id={block.id}>
                {renderInline(block.text)}
              </h2>
            ) : (
              <h3 key={key} id={block.id} className="desktop-legal-h3">
                {renderInline(block.text)}
              </h3>
            );
          case "title":
            return (
              <p key={key} className="desktop-legal-title">
                {renderInline(block.text)}
              </p>
            );
          case "quote":
            return (
              <blockquote key={key} className="desktop-legal-quote">
                <p>{renderInline(block.text)}</p>
              </blockquote>
            );
          case "list":
            return (
              <ul key={key}>
                {block.items.map((item, itemIndex) => (
                  <li key={`${key}-${itemIndex}`}>{renderInline(item)}</li>
                ))}
              </ul>
            );
          case "paragraph":
            return <p key={key}>{renderInline(block.text)}</p>;
        }
      })}
    </>
  );
}
