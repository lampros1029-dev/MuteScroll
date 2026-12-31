/** Copy rules for the tests: what holds in every language, and one file per translation. */
import type { ShellKey } from "../../app/shell/strings";
import type { Language } from "../../languages";
import type { CopyKey } from "../index";
import { de } from "./de";
import { es } from "./es";
import { fr } from "./fr";
import { pt } from "./pt";
import type { LanguageRules } from "./types";

/** Names, formats and counters: the same text in every language. */
export const SAME_COPY: readonly CopyKey[] = [
  "product",
  "connectClaude",
  "connectClaudeCode",
  "connectClaudeDesktop",
  "connectCodex",
  "connectCursor",
  "connectVsCode",
  "chatbotCounter",
  "packClaude",
  "setDownloadLimitMbps",
];

export const SAME_SHELL: readonly ShellKey[] = [
  "product",
  "compActionFailed",
  "unitBytes",
  "unitKilobytes",
  "unitMegabytes",
  "unitGigabytes",
  "unitPerSecond",
  "unitHours",
  "unitMinutes",
  "unitSeconds",
];

/** English claims and platform names, banned in every catalog and Help article. */
export const BANNED: readonly RegExp[] = [
  /\bany (public )?(video|audio|link)\b/i,
  /\bany (LLM|AI|assistant|model|chatbot)s?\b/i,
  /\bGrok\b/,
  /Developer Mode/i,
  /\b(youtube|youtu\.be|tiktok|vimeo|instagram|twitch|facebook|spotify|soundcloud)\b/i,
  /\b(price|prices|pricing plan|upgrade|trial|discount|subscription)\b/i,
  /\baward/i,
  /\bsign in\b/i,
];

export const LANGUAGE_RULES: Record<Language, LanguageRules> = {
  en: { sameCopy: [], sameShell: [], banned: [], prices: [], publicLink: /public video link/ },
  el: {
    sameCopy: [],
    sameShell: [],
    banned: [
      /οποιο(ν|σ)?δήποτε (δημόσιο )?(σύνδεσμο|βίντεο)/i,
      /οποιο(ν|σ)?δήποτε (LLM|AI|ΤΝ|βοηθό|μοντέλο|chatbot)/i,
      /βραβε/i,
      /σύνδεση στον λογαριασμό/i,
    ],
    prices: [],
    publicLink: /δημόσιο σύνδεσμο βίντεο/,
  },
  es,
  de,
  fr,
  pt,
};

/** The first line of a catalog that still holds the English placeholders. A finished translation removes it. */
export const UNTRANSLATED = "// UNTRANSLATED";

export function placeholders(text: string): string[] {
  return [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
}

/** The keys whose text is still the English one, without the words that really are the same. */
export function stillEnglish<K extends string>(
  english: Readonly<Record<K, string>>,
  translated: Readonly<Record<K, string>>,
  same: readonly K[],
): K[] {
  return (Object.keys(english) as K[]).filter((key) => translated[key] === english[key] && !same.includes(key));
}
