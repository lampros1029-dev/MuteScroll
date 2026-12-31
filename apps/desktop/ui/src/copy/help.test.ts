import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { LANGUAGE_CODES, LANGUAGES } from "../languages";
import { HELP_ORDER, helpArticles } from "./help";

const here = dirname(fileURLToPath(import.meta.url));
const uiHelp = join(here, "../help");
const bundledHelp = join(here, "../../../resources/help");

const sorted = (names: readonly string[]) => [...names].sort();
const filesIn = (dir: string) => sorted(readdirSync(dir));
const count = (text: string, pattern: RegExp) => (text.match(pattern) ?? []).length;

/** What a translation keeps: the headings, the numbered steps, the bullets, the code and the links. */
function shape(markdown: string) {
  return {
    headings: count(markdown, /^#{1,6} /gm),
    steps: count(markdown, /^\d+\. /gm),
    bullets: count(markdown, /^[-*] /gm),
    code: count(markdown, /`[^`\n]+`/g),
    links: count(markdown, /\]\(|https?:\/\//g),
  };
}

/** The lines of a sentence or more; a short line may be a name that is the same everywhere. */
const sentences = (markdown: string) =>
  markdown
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 30);

describe("help articles", () => {
  it("has a folder for every language and no other, in the app and in the bundle", () => {
    expect(filesIn(uiHelp)).toEqual(sorted(LANGUAGE_CODES));
    expect(filesIn(bundledHelp)).toEqual(sorted(LANGUAGE_CODES));
  });

  it("covers the starter topics in English, on this PC", () => {
    for (const id of ["getting-started", "add-transcripts", "first-chatbot", "timestamps", "privacy", "uninstall"]) {
      const article = helpArticles.en.find((item) => item.id === id);
      expect(article?.markdown.startsWith("# "), id).toBe(true);
      expect(article?.markdown, id).toContain("this PC");
    }
  });
});

describe.each(LANGUAGES)("help: $englishName", ({ code }) => {
  it("has every article, in the order of the Help list, and no file that is not in the list", () => {
    expect(helpArticles[code].map((article) => article.id)).toEqual([...HELP_ORDER]);
    expect(filesIn(join(uiHelp, code))).toEqual(sorted(HELP_ORDER.map((id) => `${id}.md`)));
  });

  it("keeps the app's copy identical to resources/help", () => {
    expect(filesIn(join(bundledHelp, code))).toEqual(filesIn(join(uiHelp, code)));
    for (const name of filesIn(join(uiHelp, code))) {
      const same = readFileSync(join(uiHelp, code, name)).equals(readFileSync(join(bundledHelp, code, name)));
      expect(same, `${code}/${name}`).toBe(true);
    }
  }, 60_000);

  it("keeps the headings, steps, code and links of the English article", () => {
    for (const article of helpArticles[code]) {
      const english = helpArticles.en.find((item) => item.id === article.id);
      expect(shape(article.markdown), article.id).toEqual(shape(english?.markdown ?? ""));
      expect(article.title.trim(), article.id).not.toBe("");
    }
  });
});

describe.each(LANGUAGES.filter(({ code }) => code !== "en"))("help translated: $englishName", ({ code }) => {
  it("has no English sentence left", () => {
    const english = new Set(helpArticles.en.flatMap((article) => sentences(article.markdown)));
    const left = helpArticles[code]
      .filter((article) => sentences(article.markdown).some((line) => english.has(line)))
      .map((article) => article.id);
    expect(left).toEqual([]);
  });
});
