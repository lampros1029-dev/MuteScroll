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
  it("keeps UI copies identical to resources/help/en", () => {
    const names = readdirSync(resourcesHelp).filter((name) => name.endsWith(".md")).sort();
    expect(names.length).toBeGreaterThan(0);
    for (const name of names) {
      const resource = readFileSync(join(resourcesHelp, name), "utf8");
      const ui = readFileSync(join(uiHelp, name), "utf8");
      expect(ui, name).toBe(resource);
    }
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
  });
});
