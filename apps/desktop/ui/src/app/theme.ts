import { useEffect, useState } from "react";
import { isLanguage, languageInfo, pickLanguage, type AstryxLocale, type Language } from "../languages";

export type ThemeMode = "system" | "light" | "dark";
export type UiLanguage = Language;

const THEME_KEY = "ms_desktop_theme";
/** Same key and event as `src/copy/index.ts`, so every screen switches together. */
const LANGUAGE_KEY = "ms_desktop_language";
const LANGUAGE_EVENT = "ms-language-change";

export function storedTheme(): ThemeMode {
  try {
    const value = window.localStorage.getItem(THEME_KEY);
    if (value === "light" || value === "dark" || value === "system") {
      return value;
    }
  } catch {
    return "system";
  }
  return "system";
}

export function isThemeMode(value: unknown): value is ThemeMode {
  return value === "system" || value === "light" || value === "dark";
}

export function saveTheme(theme: ThemeMode) {
  try {
    window.localStorage.setItem(THEME_KEY, theme);
  } catch {
    // Preview still applies the in-memory theme.
  }
}

/** Windows UI language through WebView2 (`navigator.languages`): the first one the app has, else English. */
export function systemLanguage(): UiLanguage {
  if (typeof navigator === "undefined") {
    return pickLanguage([]);
  }
  return pickLanguage(navigator.languages?.length ? navigator.languages : [navigator.language]);
}

function readStoredLanguage(): UiLanguage | null {
  try {
    const value = window.localStorage.getItem(LANGUAGE_KEY);
    return isLanguage(value) ? value : null;
  } catch {
    return null;
  }
}

/** Stored language, else the Windows language. */
export function storedLanguage(): UiLanguage {
  return readStoredLanguage() ?? systemLanguage();
}

export function applyDocumentLanguage(language: UiLanguage = storedLanguage()) {
  document.documentElement.lang = language;
}

/** Stores the language, sets `<html lang>` and tells every screen to re-render. */
export function saveLanguage(language: UiLanguage) {
  try {
    window.localStorage.setItem(LANGUAGE_KEY, language);
  } catch {
    // The in-memory event still switches the screens that are open.
  }
  applyDocumentLanguage(language);
  window.dispatchEvent(new CustomEvent(LANGUAGE_EVENT, { detail: language }));
}

/**
 * Writes the Windows language on first start, so screens that read the stored
 * value (and default to English) agree with the shell from the first frame.
 */
export function ensureLanguageStored(): UiLanguage {
  const stored = readStoredLanguage();
  if (stored) {
    applyDocumentLanguage(stored);
    return stored;
  }
  const detected = systemLanguage();
  try {
    window.localStorage.setItem(LANGUAGE_KEY, detected);
  } catch {
    // Nothing to persist in a locked-down preview.
  }
  applyDocumentLanguage(detected);
  return detected;
}

export function useUiLanguage(): UiLanguage {
  const [language, setLanguage] = useState<UiLanguage>(storedLanguage);
  useEffect(() => {
    const sync = () => setLanguage(storedLanguage());
    window.addEventListener(LANGUAGE_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(LANGUAGE_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);
  return language;
}

/** Locale for `Intl` numbers and sizes ("1,6 GB" in Greek). */
export function localeFor(language: UiLanguage): string {
  return languageInfo(language).locale;
}

/** Locale for Astryx's own strings (skip link, dialogs, menus): the catalog it ships for the language. */
export function astryxLocale(language: UiLanguage): AstryxLocale {
  return languageInfo(language).astryxLocale;
}
