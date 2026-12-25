// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const SRC = fileURLToPath(new URL("..", import.meta.url));

function sources(): ReadonlyArray<{ readonly name: string; readonly text: string }> {
  return readdirSync(SRC, { recursive: true, encoding: "utf8" })
    .filter((name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name))
    // Wrapped JSX text is joined, so a phrase split over two lines is still found.
    .map((name) => ({ name, text: readFileSync(join(SRC, name), "utf8").replace(/\s+/g, " ") }));
}

const SOURCES = sources();

function filesWith(pattern: RegExp): string[] {
  return SOURCES
    .filter(({ text }) => pattern.test(text))
    .map(({ name }) => name);
}

describe("site copy rules", () => {
  // "does not operate any video platform" on the legal pages is a disclaimer, not a promise.
  it("never promises any video or any link", () => {
    expect(filesWith(/\bany (public )?(video|audio|link)\b(?! (host|platform)\b)/i)).toEqual([]);
  });

  it("lists upload formats from one constant only", () => {
    expect(filesWith(/MP4, MOV/).map((name) => name.replaceAll("\\", "/"))).toEqual(["lib/upload.ts"]);
  });
});

// ---------- Rules added with MuteScroll Desktop (plan 8.5, D11) ----------

const posix = (name: string) => name.replaceAll("\\", "/");

/** Host-matching code, not copy: it has to name the hosts whose timestamps it builds. */
const HOST_CODE = new Set(["lib/seek-url.ts"]);

/** The desktop page, its data, and the legal pages: the strictest copy on the site. */
function isDesktopOrLegal(name: string): boolean {
  const path = posix(name);
  return (
    path.startsWith("app/desktop/") ||
    /^lib\/desktop[^/]*\.ts$/.test(path) ||
    /^app\/(privacy|terms|refunds|legal|subprocessors)\//.test(path)
  );
}

function isDesktop(name: string): boolean {
  const path = posix(name);
  return path.startsWith("app/desktop/") || /^lib\/desktop[^/]*\.ts$/.test(path);
}

function filesWhere(pattern: RegExp, scope: (name: string) => boolean): string[] {
  return SOURCES.filter(({ name, text }) => scope(name) && pattern.test(text)).map(({ name }) => posix(name));
}

const RULES = {
  anyAssistant: /\bany (LLM|AI|assistant|model|chatbot)s?\b/i,
  anyAssistantGreek: /οποι\p{L}{0,3}δήποτε\s+(LLM|AI|ΤΝ|τεχνητ\p{L}*|βοηθ\p{L}*|μοντέλ\p{L}*|chatbot\p{L}*)/iu,
  videoPlatforms: /\b(YouTube|TikTok|Instagram|Vimeo|Twitch|Facebook|Dailymotion|Rumble|Bilibili|SoundCloud)\b/i,
  videoPlatformsStrict: /\b(Twitter|X\.com)\b/i,
  greekPlatforms: /γιουτιούμπ|τικτόκ|ινσταγκράμ|φέισμπουκ/iu,
  awardClaims: /\baward[- ]winning\b|\bwon (an? |the )?\w* ?awards?\b|\bawwwards\b|βραβευμέν/iu,
  grok: /\bGrok\b/,
  developerMode: /\bDeveloper Mode\b/i,
  bannedVendors: /\b(Scrape ?Creators|Supadata|Uptime ?Robot|Cursor Directory|xAI)\b/i,
  appOnlyAssistants: /\b(Windsurf|Antigravity|LM Studio|Zed|Cline)\b/,
  prices: /[$€£]\s?\d|\b(upgrade|free trial|trial period|discount|checkout|\/pricing)\b/i,
  desktopFormats: /TXT, Markdown, SRT, VTT, JSON and DOCX/,
} as const;

describe("copy rule patterns", () => {
  // Each pattern is checked against sample text, so a broken regex cannot pass by matching nothing.
  it.each([
    ["anyAssistant", "Works with any LLM you like", "Works with the assistant you connect"],
    ["anyAssistant", "Connect any assistant", "Connect an assistant"],
    ["anyAssistantGreek", "Συνδέστε οποιονδήποτε βοηθό", "Συνδέστε έναν βοηθό"],
    ["anyAssistantGreek", "με οποιοδήποτε μοντέλο", "με το μοντέλο σας"],
    ["anyAssistantGreek", "οποιαδήποτε τεχνητή νοημοσύνη", "η τεχνητή νοημοσύνη"],
    ["videoPlatforms", "Paste a YouTube link", "Paste a public video link"],
    ["videoPlatformsStrict", "share it on Twitter", "share it"],
    ["greekPlatforms", "ένα βίντεο στο Γιουτιούμπ", "ένα δημόσιο βίντεο"],
    ["awardClaims", "An award-winning app", "No award is claimed here"],
    ["awardClaims", "We won an Awwwards prize", "No awards"],
    ["grok", "Ask Grok", "Ask Claude"],
    ["developerMode", "Turn on Developer Mode", "Open Settings"],
    ["bannedVendors", "powered by Supadata", "powered by Groq"],
    ["appOnlyAssistants", "Connect Windsurf", "Connect Cursor"],
    ["prices", "Only $9 a month", "Free for non-commercial use"],
    ["prices", "Upgrade to Pro", "Open the transcriber"],
  ] as const)("%s catches %j and allows %j", (rule, bad, good) => {
    expect(RULES[rule].test(bad)).toBe(true);
    expect(RULES[rule].test(good)).toBe(false);
  });
});

describe("site copy rules for assistants, platforms and vendors", () => {
  it("never says any LLM, AI, assistant, model or chatbot", () => {
    expect(filesWhere(RULES.anyAssistant, () => true)).toEqual([]);
  });

  it("never says the Greek equivalent", () => {
    expect(filesWhere(RULES.anyAssistantGreek, () => true)).toEqual([]);
  });

  it("names no video platform outside host-matching code", () => {
    expect(filesWhere(RULES.videoPlatforms, (name) => !HOST_CODE.has(posix(name)))).toEqual([]);
    expect(filesWhere(RULES.greekPlatforms, () => true)).toEqual([]);
  });

  // The site's social-card metadata uses the `twitter` key, so this one is scoped.
  it("names no social video host on the desktop and legal pages", () => {
    expect(filesWhere(RULES.videoPlatformsStrict, isDesktopOrLegal)).toEqual([]);
  });

  it("claims no award", () => {
    expect(filesWhere(RULES.awardClaims, () => true)).toEqual([]);
  });

  it("never shows the Grok mark or tells people to turn on Developer Mode", () => {
    expect(filesWhere(RULES.grok, () => true)).toEqual([]);
    expect(filesWhere(RULES.developerMode, () => true)).toEqual([]);
  });

  it("names no vendor that was taken off user-facing surfaces", () => {
    expect(filesWhere(RULES.bannedVendors, () => true)).toEqual([]);
  });

  // D11 (b): these appear in the desktop app's "More assistants" list only, never on the website.
  // "Continue" and "Jan" are on that list too, but they are ordinary words, so no pattern can ban them.
  it("keeps the app-only assistant names off the website", () => {
    expect(filesWhere(RULES.appOnlyAssistants, () => true)).toEqual([]);
  });

  it("shows no prices, upgrades, trials or discounts on the desktop pages", () => {
    expect(filesWhere(RULES.prices, isDesktop)).toEqual([]);
  });

  it("lists desktop import formats from one constant only", () => {
    expect(filesWhere(RULES.desktopFormats, () => true)).toEqual(["lib/desktop-release.ts"]);
  });
});
