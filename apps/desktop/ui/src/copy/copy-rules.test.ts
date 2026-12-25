import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { copyEl } from "./el";
import { copy } from "./en";
import { catalogs, copyFor, fill } from "./index";
import { helpArticlesEl } from "./help-el";
import { helpArticles } from "./help-en";

const banned = [
  /\bany (public )?(video|audio|link)\b/i,
  /\bany (LLM|AI|assistant|model|chatbot)s?\b/i,
  /\bGrok\b/,
  /Developer Mode/i,
  /\b(youtube|youtu\.be|tiktok|vimeo|instagram|twitch|facebook|spotify|soundcloud)\b/i,
  /\b(price|prices|pricing plan|upgrade|trial|discount|subscription)\b/i,
  /\baward/i,
  /\bsign in\b/i,
];

const greekBanned = [
  /οποιο(ν|σ)?δήποτε (δημόσιο )?(σύνδεσμο|βίντεο)/i,
  /οποιο(ν|σ)?δήποτε (LLM|AI|ΤΝ|βοηθό|μοντέλο|chatbot)/i,
  /βραβε/i,
  /σύνδεση στον λογαριασμό/i,
];

/** Strings that are the same in both languages: names, formats and counters. */
const SAME_IN_BOTH = new Set<keyof typeof copy>([
  "product",
  "onboardingEnglish",
  "onboardingGreek",
  "connectClaude",
  "connectClaudeCode",
  "connectClaudeDesktop",
  "connectCodex",
  "connectCursor",
  "connectVsCode",
  "askChatbot",
  "chatbotCounter",
  "packClaude",
  "setDownloadLimitMbps",
]);

const here = dirname(fileURLToPath(import.meta.url));
const uiHelp = join(here, "../help");
const bundledHelp = join(here, "../../../resources/help");

function markdownFiles(dir: string): string[] {
  return readdirSync(dir)
    .filter((name) => name.endsWith(".md"))
    .sort();
}

function placeholders(text: string): string[] {
  return [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
}

describe("desktop copy rules", () => {
  it("keeps English copy and Help free of banned claims", () => {
    const blob = `${Object.values(copy).join("\n")}\n${helpArticles.map((article) => article.markdown).join("\n")}`;
    for (const rule of banned) {
      expect(blob, String(rule)).not.toMatch(rule);
    }
    expect(blob).toContain("this PC");
  });

  it("says public video link, never a platform", () => {
    expect(copy.addMore).toContain("public video link");
    expect(copyEl.addMore).toContain("δημόσιο σύνδεσμο βίντεο");
  });

  it("keeps Greek copy and Help drafts free of banned claims", () => {
    const blob = `${Object.values(copyEl).join("\n")}\n${helpArticlesEl.map((article) => article.markdown).join("\n")}`;
    for (const rule of [...banned, ...greekBanned]) {
      expect(blob, String(rule)).not.toMatch(rule);
    }
  });

  it("has a Greek string for every English key, with the same placeholders", () => {
    expect(Object.keys(copyEl).sort()).toEqual(Object.keys(copy).sort());
    for (const key of Object.keys(copy) as Array<keyof typeof copy>) {
      expect(placeholders(copyEl[key]), key).toEqual(placeholders(copy[key]));
      expect(copyEl[key].trim(), key).not.toBe("");
      if (!SAME_IN_BOTH.has(key)) {
        expect(copyEl[key], `${key} is untranslated`).not.toBe(copy[key]);
      }
    }
  });

  it("switches catalogs by language and fills placeholders", () => {
    expect(copyFor("en")).toBe(catalogs.en);
    expect(copyFor("el").askRefusal).toBe("Οι απομαγνητοφωνήσεις σου δεν καλύπτουν αυτό το θέμα.");
    expect(fill(copy.scanFound, { count: 6 })).toBe("We found 6 MuteScroll transcripts in Downloads. Add them?");
    expect(fill("{a} {b}", { a: 1 })).toBe("1 {b}");
  });

  it("uses the plan's key Greek strings", () => {
    expect(copyEl.promise).toBe("Ρώτα τις απομαγνητοφωνήσεις σου. Κάθε απάντηση δείχνει πού ειπώθηκε.");
    expect(copyEl.onboardingStart).toBe("Ξεκίνα");
    expect(copyEl.addSample).toBe("Δοκίμασε τη βιβλιοθήκη-δείγμα");
    expect(copyEl.openAt).toBe("Άνοιγμα στο");
    expect(copyEl.connectTitle).toBe("Σύνδεσε έναν βοηθό");
    expect(copyEl.readerFlagsNote).toBe("Οι ασαφείς λέξεις επισημαίνονται, δεν μαντεύονται.");
    expect(copyEl.searchEmpty).toBe(
      "Δεν βρέθηκε τίποτα. Δοκίμασε λιγότερες ή άλλες λέξεις, ή ψάξε σε όλες τις βιβλιοθήκες.",
    );
  });

  it("keeps bundled Help twins in sync", () => {
    for (const locale of ["en", "el"] as const) {
      const uiDir = join(uiHelp, locale);
      const bundledDir = join(bundledHelp, locale);
      expect(markdownFiles(uiDir)).toEqual(markdownFiles(bundledDir));
      for (const name of markdownFiles(uiDir)) {
        expect(readFileSync(join(uiDir, name), "utf8")).toBe(readFileSync(join(bundledDir, name), "utf8"));
      }
    }
  }, 60_000);

  it("lists every English Help file in the Help screen", () => {
    const ids = helpArticles.map((article) => `${article.id}.md`).sort();
    expect(ids).toEqual(markdownFiles(join(uiHelp, "en")));
  });
});
