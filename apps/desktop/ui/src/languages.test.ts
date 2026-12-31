import { describe, expect, it } from "vitest";
import { answerLanguageNote, applyDone, isRefusal, type Turn } from "./app/screens/Ask";
import { formatAbout, formatBytes, formatDuration, formatSpeed } from "./app/shell/format";
import { shellCatalogs } from "./app/shell/strings";
import { astryxLocale, localeFor, systemLanguage } from "./app/theme";
import { catalogs, languageOf, localeOf, plural, pluralForm } from "./copy";
import {
  isLanguage,
  LANGUAGE_CODES,
  LANGUAGES,
  languageInSentence,
  languageLabel,
  pickLanguage,
} from "./languages";

const MB = 1024 * 1024;

describe("the language table", () => {
  it("lists the six languages in the picker's order, each in its own words", () => {
    expect(LANGUAGE_CODES).toEqual(["en", "el", "es", "de", "fr", "pt"]);
    expect(LANGUAGES.map((language) => language.name)).toEqual([
      "English",
      "Ελληνικά",
      "Español",
      "Deutsch",
      "Français",
      "Português",
    ]);
    expect(LANGUAGE_CODES.map(localeFor)).toEqual(["en-GB", "el-GR", "es-ES", "de-DE", "fr-FR", "pt-BR"]);
    expect(LANGUAGE_CODES.map(localeOf)).toEqual(LANGUAGE_CODES.map(localeFor));
    expect(LANGUAGE_CODES.map(astryxLocale)).toEqual(["en", "el-GR", "es-ES", "de-DE", "fr-FR", "pt-BR"]);
    expect(LANGUAGE_CODES.map((code) => languageOf(catalogs[code]))).toEqual(LANGUAGE_CODES);
  });

  it("knows its own codes only", () => {
    expect(LANGUAGE_CODES.every(isLanguage)).toBe(true);
    for (const value of ["it", "EN", "pt-BR", "", null, undefined, 1]) {
      expect(isLanguage(value)).toBe(false);
    }
  });
});

describe("the language of Windows", () => {
  it("takes the first language the app has, in the person's order", () => {
    expect(pickLanguage(["de-AT", "en-US"])).toBe("de");
    expect(pickLanguage(["en-US", "el-GR"])).toBe("en");
    expect(pickLanguage(["it-IT", "fr-CA", "en"])).toBe("fr");
    expect(pickLanguage(["pt-PT"])).toBe("pt");
    expect(pickLanguage(["pt-BR"])).toBe("pt");
    expect(pickLanguage(["es-419"])).toBe("es");
    expect(pickLanguage(["EL"])).toBe("el");
  });

  it("is English when the app has none of them", () => {
    expect(pickLanguage(["zh-CN", "zh"])).toBe("en");
    expect(pickLanguage([])).toBe("en");
    expect(pickLanguage([undefined, 3, ""])).toBe("en");
    // Only the whole primary subtag counts: "est" is not Spanish and "fro" is not French.
    expect(pickLanguage(["est", "fro"])).toBe("en");
    expect(isLanguage(systemLanguage())).toBe(true);
  });
});

describe("the language of a transcript", () => {
  it("is named in the UI language, with a capital, for languages the UI does not have too", () => {
    expect(languageLabel("el", "en")).toBe("Greek");
    expect(languageLabel("it", "en")).toBe("Italian");
    expect(languageLabel("el", "el")).toBe("Ελληνικά");
    expect(languageLabel("en", "es")).toBe("Inglés");
    expect(languageLabel("el", "de")).toBe("Griechisch");
    expect(languageLabel("de", "fr")).toBe("Allemand");
    expect(languageLabel("en", "pt")).toBe("Inglês");
  });

  it("falls back to the code", () => {
    expect(languageLabel("zz", "en")).toBe("zz");
    expect(languageLabel("not a tag", "fr")).toBe("not a tag");
    expect(languageLabel("", "en")).toBe("");
  });

  it("has the form of a sentence in the answer note", () => {
    expect(languageInSentence("el", "en")).toBe("Greek");
    expect(languageInSentence("en", "el")).toBe("αγγλικά");
    expect(languageInSentence("de", "es")).toBe("alemán");
    expect(languageInSentence("und", "en")).toBeNull();
    const turn = { language: "it" } as Turn;
    expect(answerLanguageNote(turn, "en", catalogs.en)).toBe("Answer in Italian");
    expect(answerLanguageNote(turn, "el", catalogs.el)).toBe("Απάντηση στα ιταλικά");
    for (const code of LANGUAGE_CODES) {
      expect(answerLanguageNote({ language: code } as Turn, code, catalogs[code])).toBeNull();
    }
  });
});

describe("refusals", () => {
  it("are recognised in every language, whatever the UI language is", () => {
    for (const code of LANGUAGE_CODES) {
      expect(isRefusal(catalogs[code].askRefusal), code).toBe(true);
    }
    const turn = { answer: "", citations: [], flags: [], badges: [], summary: false } as unknown as Turn;
    const done = { answer: catalogs.el.askRefusal, citations: [] } as unknown as Parameters<typeof applyDone>[1];
    expect(applyDone(turn, done, catalogs.en).refused).toBe(true);
  });
});

describe("singular and plural", () => {
  it("follows the language: French and Portuguese count 0 and 1.5 as one", () => {
    const forms = (count: number) => LANGUAGE_CODES.map((code) => pluralForm(count, code));
    expect(forms(1)).toEqual(["one", "one", "one", "one", "one", "one"]);
    expect(forms(2)).toEqual(["other", "other", "other", "other", "other", "other"]);
    expect(forms(0)).toEqual(["other", "other", "other", "other", "one", "one"]);
    expect(forms(1.5)).toEqual(["other", "other", "other", "other", "one", "one"]);
    // "many" in Spanish, French and Portuguese: the catalogs have two forms, so it is the plural.
    expect(forms(1_000_000)).toEqual(["other", "other", "other", "other", "other", "other"]);
  });

  it("fills the count in both forms", () => {
    expect(plural(1, catalogs.en.scanFoundOne, catalogs.en.scanFound)).toBe(
      "We found 1 MuteScroll transcript in Downloads. Add it?",
    );
  });
});

describe("sizes and times", () => {
  it("writes the numbers the way each language does, with the catalog's units", () => {
    for (const code of LANGUAGE_CODES) {
      const s = shellCatalogs[code];
      const decimal = code === "en" ? "12.4" : "12,4";
      const size = s.unitMegabytes.replace("{n}", decimal);
      expect(formatSpeed(12.4 * MB, code), code).toBe(s.unitPerSecond.replace("{size}", size));
      expect(formatBytes(310 * MB, code), code).toBe(s.unitMegabytes.replace("{n}", "310"));
      expect(formatDuration(70, code), code).toBe(
        `${s.unitMinutes.replace("{n}", "1")} ${s.unitSeconds.replace("{n}", "10")}`,
      );
      expect(formatAbout(30, code), code).toBe(s.aboutUnderMinute);
      expect(formatAbout(60, code), code).toBe(s.aboutMinutesOne.replace("{n}", "1"));
      expect(formatAbout(170, code), code).toBe(s.aboutMinutesOther.replace("{n}", "3"));
      expect(formatAbout(2.5 * 3600, code), code).toBe(s.aboutHoursOther.replace("{n}", code === "en" ? "2.5" : "2,5"));
    }
  });

  it("has a Greek singular", () => {
    expect(formatAbout(60, "el")).toBe("περίπου 1 λεπτό");
    expect(formatAbout(120, "el")).toBe("περίπου 2 λεπτά");
  });
});
