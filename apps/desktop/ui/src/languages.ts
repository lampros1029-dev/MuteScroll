/**
 * The UI languages, in the order every picker shows them. This is the only list: the copy
 * catalogs, the Help folders, the Astryx strings and the IPC types all follow it, so a missing
 * language is a TypeScript error or a failing test.
 */
export const LANGUAGES = [
  { code: "en", name: "English", englishName: "English", locale: "en-GB", astryxLocale: "en" },
  { code: "el", name: "Ελληνικά", englishName: "Greek", locale: "el-GR", astryxLocale: "el-GR" },
  { code: "es", name: "Español", englishName: "Spanish", locale: "es-ES", astryxLocale: "es-ES" },
  { code: "de", name: "Deutsch", englishName: "German", locale: "de-DE", astryxLocale: "de-DE" },
  { code: "fr", name: "Français", englishName: "French", locale: "fr-FR", astryxLocale: "fr-FR" },
  { code: "pt", name: "Português", englishName: "Portuguese", locale: "pt-BR", astryxLocale: "pt-BR" },
] as const;

export type LanguageInfo = (typeof LANGUAGES)[number];
export type Language = LanguageInfo["code"];
export type AstryxLocale = LanguageInfo["astryxLocale"];

export const DEFAULT_LANGUAGE: Language = "en";

export const LANGUAGE_CODES: readonly Language[] = LANGUAGES.map((language) => language.code);

export function isLanguage(value: unknown): value is Language {
  return LANGUAGES.some((language) => language.code === value);
}

export function languageInfo(code: Language): LanguageInfo {
  return LANGUAGES.find((language) => language.code === code) ?? LANGUAGES[0];
}

/**
 * The UI language for `navigator.languages`: the first tag, in the person's own order, whose
 * primary subtag we have ("pt-PT" and "pt-BR" both give "pt"), else English.
 */
export function pickLanguage(tags: readonly unknown[]): Language {
  for (const tag of tags) {
    const primary = typeof tag === "string" ? tag.trim().toLowerCase().split(/[-_]/)[0] : null;
    if (isLanguage(primary)) {
      return primary;
    }
  }
  return DEFAULT_LANGUAGE;
}

const displayNames = new Map<Language, Intl.DisplayNames>();

/** The language's name as `Intl` writes it in the UI language, or null for a code it does not know. */
function displayName(code: string, uiLanguage: Language): string | null {
  try {
    let names = displayNames.get(uiLanguage);
    if (!names) {
      names = new Intl.DisplayNames([languageInfo(uiLanguage).locale], { type: "language", fallback: "none" });
      displayNames.set(uiLanguage, names);
    }
    return names.of(code) ?? null;
  } catch {
    // Not a language tag at all (`Intl` throws a RangeError).
    return null;
  }
}

/**
 * The language of a transcript, for a label: "Greek", "Griechisch", "Italiano". A transcript may be
 * in any language, not only in one the UI has; a code `Intl` does not know is shown as it is.
 */
export function languageLabel(code: string, uiLanguage: Language): string {
  const [first = "", ...rest] = displayName(code, uiLanguage) ?? "";
  return first ? first.toLocaleUpperCase(languageInfo(uiLanguage).locale) + rest.join("") : code;
}

/**
 * The same name inside a sentence ("Answer in Greek", "Respuesta en griego"), or null when there
 * is no name to write. `Intl` already uses the sentence form, except in Greek, where it writes a
 * capital and the sentence takes a small letter ("στα αγγλικά").
 */
export function languageInSentence(code: string, uiLanguage: Language): string | null {
  const name = displayName(code, uiLanguage);
  return name && uiLanguage === "el" ? name.toLocaleLowerCase(languageInfo("el").locale) : name;
}
