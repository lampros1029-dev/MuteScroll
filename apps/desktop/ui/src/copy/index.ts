import { useEffect, useState } from "react";
import { copyEl } from "./el";
import { copy as copyEn } from "./en";

export type CopyKey = keyof typeof copyEn;
export type Copy = { readonly [K in CopyKey]: string };
export type Language = "en" | "el";

const LANGUAGE_KEY = "ms_desktop_language";
const LANGUAGE_EVENT = "ms-language-change";

export const catalogs: Record<Language, Copy> = { en: copyEn, el: copyEl };

export function currentLanguage(): Language {
  try {
    return window.localStorage.getItem(LANGUAGE_KEY) === "el" ? "el" : "en";
  } catch {
    return "en";
  }
}

export function copyFor(language: Language): Copy {
  return catalogs[language];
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

/** The copy catalog for the UI language (English or Greek). */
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
  return language === "el" ? "el-GR" : "en-GB";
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

/** "one" or "other" for `count` in the UI language (English and Greek both have two forms). */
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
