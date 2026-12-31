import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { shellCatalogs } from "../app/shell/strings";
import { LANGUAGES } from "../languages";
import { helpArticles } from "./help";
import { catalogs, copyFor, fill, type CopyKey } from "./index";
import {
  BANNED,
  LANGUAGE_RULES,
  placeholders,
  SAME_COPY,
  SAME_SHELL,
  stillEnglish,
  UNTRANSLATED,
} from "./rules";

const here = dirname(fileURLToPath(import.meta.url));
const translations = LANGUAGES.filter(({ code }) => code !== "en");

describe.each(LANGUAGES)("copy rules: $englishName", ({ code }) => {
  const rules = LANGUAGE_RULES[code];
  const sources = [
    { name: "copy", english: catalogs.en as Record<string, string>, text: catalogs[code] as Record<string, string> },
    {
      name: "shell",
      english: shellCatalogs.en as Record<string, string>,
      text: shellCatalogs[code] as Record<string, string>,
    },
  ];

  it("has every key, in the English order, with the same placeholders and never empty", () => {
    for (const { name, english, text } of sources) {
      expect(Object.keys(text), name).toEqual(Object.keys(english));
      for (const key of Object.keys(english)) {
        expect(placeholders(text[key]), `${name}.${key}`).toEqual(placeholders(english[key]));
        expect(text[key].trim(), `${name}.${key}`).not.toBe("");
      }
    }
  });

  it("makes no banned claim in the app or in Help", () => {
    const { connectTry, ...copy } = catalogs[code];
    const app = [...Object.values(copy), ...Object.values(shellCatalogs[code])].join("\n");
    const help = helpArticles[code].map((article) => article.markdown).join("\n");
    for (const rule of [...BANNED, ...rules.banned]) {
      expect(`${app}\n${connectTry}\n${help}`, String(rule)).not.toMatch(rule);
    }
    for (const rule of rules.prices) {
      expect(`${app}\n${help}`, String(rule)).not.toMatch(rule);
    }
  });
});

describe.each(translations)("translation finished: $englishName", ({ code }) => {
  const rules = LANGUAGE_RULES[code];

  it("has no English text left in the app", () => {
    expect(stillEnglish(catalogs.en, catalogs[code], [...SAME_COPY, ...rules.sameCopy]), "copy").toEqual([]);
    expect(stillEnglish(shellCatalogs.en, shellCatalogs[code], [...SAME_SHELL, ...rules.sameShell]), "shell").toEqual([]);
  });

  it("no longer carries the untranslated marker", () => {
    for (const file of [`${code}.ts`, `../app/shell/strings/${code}.ts`]) {
      expect(readFileSync(join(here, file), "utf8").includes(UNTRANSLATED), file).toBe(false);
    }
  });

  it("says public video link, never a platform", () => {
    expect(catalogs[code].addMore).toMatch(rules.publicLink);
    expect(shellCatalogs[code].homeGetMore).toMatch(rules.publicLink);
  });
});

describe("desktop copy", () => {
  it("says what stays on this PC and where more transcripts come from", () => {
    expect(Object.values(catalogs.en).join("\n")).toContain("this PC");
    expect(catalogs.en.addMore).toContain("public video link");
    expect(shellCatalogs.en.homeGetMore).toContain("public video link");
  });

  it("switches catalogs by language and fills placeholders", () => {
    for (const { code } of LANGUAGES) {
      expect(copyFor(code)).toBe(catalogs[code]);
    }
    expect(copyFor("el").askRefusal).toBe("Οι απομαγνητοφωνήσεις σου δεν καλύπτουν αυτό το θέμα.");
    expect(fill(catalogs.en.scanFound, { count: 6 })).toBe("We found 6 MuteScroll transcripts in Downloads. Add them?");
    expect(fill("{a} {b}", { a: 1 })).toBe("1 {b}");
  });

  it("writes the number as a placeholder in every singular, because French and Portuguese use it for 0 too", () => {
    const singulars = (Object.keys(catalogs.en) as CopyKey[]).filter(
      (key) => key.endsWith("One") && `${key.slice(0, -3)}` in catalogs.en && catalogs.en[key.slice(0, -3) as CopyKey].includes("{count}"),
    );
    expect(singulars.length).toBeGreaterThan(3);
    for (const { code } of LANGUAGES) {
      for (const key of singulars) {
        expect(catalogs[code][key], `${code}.${key}`).toContain("{count}");
      }
    }
  });

  it("uses the plan's key Greek strings", () => {
    const el = catalogs.el;
    expect(el.promise).toBe("Ρώτα τις απομαγνητοφωνήσεις σου. Κάθε απάντηση δείχνει πού ειπώθηκε.");
    expect(el.onboardingStart).toBe("Ξεκίνα");
    expect(el.addSample).toBe("Δοκίμασε τη βιβλιοθήκη-δείγμα");
    expect(el.openAt).toBe("Άνοιγμα στο");
    expect(el.connectTitle).toBe("Σύνδεσε έναν βοηθό");
    expect(el.readerFlagsNote).toBe("Οι ασαφείς λέξεις επισημαίνονται, δεν μαντεύονται.");
    expect(el.searchEmpty).toBe(
      "Δεν βρέθηκε τίποτα. Δοκίμασε λιγότερες ή άλλες λέξεις, ή ψάξε σε όλες τις βιβλιοθήκες.",
    );
  });
});
