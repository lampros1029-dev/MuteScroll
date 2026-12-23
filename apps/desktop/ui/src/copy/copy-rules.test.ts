import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { copy } from "./en";
import { helpArticlesEl } from "./help-el";
import { helpArticles } from "./help-en";

const banned = [
  /\bany (public )?(video|audio|link)\b/i,
  /\bany (LLM|AI|assistant|model|chatbot)s?\b/i,
  /\bGrok\b/,
  /Developer Mode/i,
  /\b(youtube|youtu\.be|tiktok|vimeo)\b/i,
  /\b(price|upgrade|trial|discount)\b/i,
];

const greekBanned = [
  /οποιο(ν|σ)?δήποτε (δημόσιο )?(σύνδεσμο|βίντεο)/i,
  /οποιο(ν|σ)?δήποτε (LLM|AI|ΤΝ|βοηθό|μοντέλο|chatbot)/i,
];

const here = dirname(fileURLToPath(import.meta.url));
const uiHelp = join(here, "../help");
const bundledHelp = join(here, "../../../resources/help");

function markdownFiles(dir: string): string[] {
  return readdirSync(dir)
    .filter((name) => name.endsWith(".md"))
    .sort();
}

describe("desktop copy rules", () => {
  it("keeps starter copy free of banned claims", () => {
    const blob = `${Object.values(copy).join("\n")}\n${helpArticles
      .map((article) => article.markdown)
      .join("\n")}`;
    for (const rule of banned) {
      expect(blob, String(rule)).not.toMatch(rule);
    }
    expect(blob).not.toMatch(/sign in/i);
    expect(blob).toContain("this PC");
  });

  it("keeps Greek Help drafts free of banned claims", () => {
    const blob = helpArticlesEl.map((article) => article.markdown).join("\n");
    for (const rule of [...banned, ...greekBanned]) {
      expect(blob, String(rule)).not.toMatch(rule);
    }
    expect(blob).not.toMatch(/σύνδεση στον λογαριασμό/i);
  });

  it("keeps bundled Help twins in sync", () => {
    for (const locale of ["en", "el"] as const) {
      const uiDir = join(uiHelp, locale);
      const bundledDir = join(bundledHelp, locale);
      expect(markdownFiles(uiDir)).toEqual(markdownFiles(bundledDir));
      for (const name of markdownFiles(uiDir)) {
        expect(readFileSync(join(uiDir, name), "utf8")).toBe(
          readFileSync(join(bundledDir, name), "utf8"),
        );
      }
    }
  });
});
