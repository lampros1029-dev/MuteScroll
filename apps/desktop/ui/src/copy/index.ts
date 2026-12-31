import { useEffect, useState } from "react";
import { DEFAULT_LANGUAGE, isLanguage, LANGUAGE_CODES, languageInfo, type Language } from "../languages";
import { copyDe } from "./de";
import { copyEl } from "./el";
import { copy as copyEn } from "./en";
import { copyEs } from "./es";
import { copyFr } from "./fr";
import { copyPt } from "./pt";

export type CopyKey = keyof typeof copyEn;
export type Copy = { readonly [K in CopyKey]: string };
export type { Language } from "../languages";

const LANGUAGE_KEY = "ms_desktop_language";
const LANGUAGE_EVENT = "ms-language-change";

export const catalogs: Record<Language, Copy> = {
  en: copyEn,
  el: copyEl,
  es: copyEs,
  de: copyDe,
  fr: copyFr,
  pt: copyPt,
};

export function currentLanguage(): Language {
  try {
    const value = window.localStorage.getItem(LANGUAGE_KEY);
    return isLanguage(value) ? value : DEFAULT_LANGUAGE;
  } catch {
    return DEFAULT_LANGUAGE;
  }
}

export function copyFor(language: Language): Copy {
  return catalogs[language];
}

/** The language of a catalog, for helpers that are handed the copy and also format dates or numbers. */
export function languageOf(copy: Copy): Language {
  return LANGUAGE_CODES.find((code) => catalogs[code] === copy) ?? DEFAULT_LANGUAGE;
}

/** Stores the UI language and tells every mounted screen to re-render. */
export function setLanguage(language: Language) {
  try {
    window.localStorage.setItem(LANGUAGE_KEY, language);
  } catch {
    // The in-memory event still switches the screens that are open.
  }
  if (typeof document !== "undefined") {
    document.documentElement.lang = language;
  }
  window.dispatchEvent(new CustomEvent(LANGUAGE_EVENT, { detail: language }));
}

/** The copy catalog for the UI language. */
export function useCopy(): Copy {
  const [language, setState] = useState<Language>(currentLanguage);
  useEffect(() => {
    const sync = () => setState(currentLanguage());
    window.addEventListener(LANGUAGE_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(LANGUAGE_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);
  return catalogs[language];
}

/** Locale for `Intl` dates, numbers and sizes ("1,6 GB" in Greek). */
export function localeOf(language: Language): string {
  return languageInfo(language).locale;
}

export function useLanguage(): Language {
  const [language, setState] = useState<Language>(currentLanguage);
  useEffect(() => {
    const sync = () => setState(currentLanguage());
    window.addEventListener(LANGUAGE_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(LANGUAGE_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);
  return language;
}

/**
 * "one" or "other" for `count` in the UI language. The catalogs have these two forms; every other
 * category ("many" for a million in Spanish, French and Portuguese) takes the plural. French and
 * Portuguese use the singular for 0 and for 1.5 too.
 */
export function pluralForm(count: number, language: Language = currentLanguage()): "one" | "other" {
  return new Intl.PluralRules(localeOf(language)).select(count) === "one" ? "one" : "other";
}

/** Picks the singular or plural template for `count`, then fills it. */
export function plural(count: number, one: string, other: string, values: Record<string, string | number> = {}): string {
  return fill(pluralForm(count) === "one" ? one : other, { count, ...values });
}

/** Replaces `{name}` placeholders. */
export function fill(template: string, values: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (match, key: string) =>
    values[key] !== undefined ? String(values[key]) : match,
  );
}
