/**
 * The Help articles, one Markdown file per article and language in `src/help/<language>/`.
 * `resources/help/` holds the same files for the installed app; `help.test.ts` keeps the two
 * folders identical and every language complete.
 */
import { LANGUAGES, type Language } from "../languages";

export type HelpArticle = {
  id: string;
  title: string;
  body: string;
  markdown: string;
};

/** The order of the Help list, the same in every language. */
export const HELP_ORDER = [
  "getting-started",
  "add-transcripts",
  "formats",
  "libraries",
  "search",
  "first-chatbot",
  "timestamps",
  "citations",
  "speed",
  "connect-claude",
  "connect-codex",
  "connect-cursor",
  "connect-claude-desktop",
  "connect-vscode",
  "connect-more",
  "knowledge-packs",
  "move-pc",
  "privacy",
  "shortcuts",
  "fix-problem",
  "uninstall",
] as const;

const files = import.meta.glob<string>("../help/*/*.md", { query: "?raw", import: "default", eager: true });

export function article(id: string, markdown: string): HelpArticle {
  const lines = markdown
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  const title = (lines[0] ?? id).replace(/^#\s*/, "");
  const body = lines[1] ?? "";
  return { id, title, body, markdown };
}

function load(language: Language): HelpArticle[] {
  return HELP_ORDER.flatMap((id) => {
    const markdown = files[`../help/${language}/${id}.md`];
    return markdown === undefined ? [] : [article(id, markdown)];
  });
}

/** The articles each language has, in the order of the Help list. */
export const helpArticles = Object.fromEntries(
  LANGUAGES.map(({ code }) => [code, load(code)]),
) as Record<Language, HelpArticle[]>;
