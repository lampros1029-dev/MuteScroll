/**
 * Strings for the shell and the core screens (onboarding, Home, Components, Splash, Settings,
 * Advanced, Repair): one file per language of `src/languages.ts`.
 */
import type { Language } from "../../../languages";
import { useUiLanguage } from "../../theme";
import { de } from "./de";
import { el } from "./el";
import { en, type ShellStrings } from "./en";
import { es } from "./es";
import { fr } from "./fr";
import { pt } from "./pt";

export type { ShellKey, ShellStrings } from "./en";

export const shellCatalogs: Record<Language, ShellStrings> = { en, el, es, de, fr, pt };

export function shellStringsFor(language: Language): ShellStrings {
  return shellCatalogs[language];
}

/** Shell strings for the current UI language; re-renders when it changes. */
export function useShellStrings(): ShellStrings {
  return shellCatalogs[useUiLanguage()];
}

/** Replaces `{name}` placeholders. */
export function fill(template: string, values: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (match, key: string) =>
    values[key] !== undefined ? String(values[key]) : match,
  );
}
