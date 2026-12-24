import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { helpArticles } from "./help-en";

const here = dirname(fileURLToPath(import.meta.url));
const uiHelp = join(here, "../help/en");
const resourcesHelp = join(here, "../../../resources/help/en");

const required = [
  "getting-started.md",
  "add-transcripts.md",
  "first-chatbot.md",
  "timestamps.md",
  "privacy.md",
  "uninstall.md",
];

describe("help articles", () => {
  it("keeps UI copies identical to resources/help (English and the Greek drafts)", () => {
    for (const language of ["en", "el"]) {
      const resources = join(here, `../../../resources/help/${language}`);
      const ui = join(here, `../help/${language}`);
      const names = readdirSync(resources).filter((name) => name.endsWith(".md")).sort();
      expect(names.length).toBeGreaterThan(0);
      expect(readdirSync(ui).filter((name) => name.endsWith(".md")).sort(), language).toEqual(names);
      for (const name of names) {
        expect(readFileSync(join(ui, name), "utf8"), `${language}/${name}`).toBe(
          readFileSync(join(resources, name), "utf8"),
        );
      }
    }
  }, 120_000);

  it("has an English article for every bundled file, and every article is in the Help list", () => {
    const names = readdirSync(uiHelp)
      .filter((name) => name.endsWith(".md"))
      .map((name) => name.replace(/\.md$/, ""))
      .sort();
    expect(helpArticles.map((article) => article.id).sort()).toEqual(names);
  });

  it("ships the starter English articles", () => {
    for (const name of required) {
      const markdown = readFileSync(join(resourcesHelp, name), "utf8");
      expect(markdown.startsWith("# ")).toBe(true);
      expect(markdown).toContain("this PC");
    }
    expect(helpArticles.map((article) => article.id)).toEqual(
      expect.arrayContaining([
        "getting-started",
        "add-transcripts",
        "first-chatbot",
        "timestamps",
        "privacy",
        "uninstall",
      ]),
    );
  }, 120_000);
});
