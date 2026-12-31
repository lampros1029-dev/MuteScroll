import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { shellCatalogs, type ShellStrings } from "../src/app/shell/strings";
import { catalogs, type Copy } from "../src/copy";
import { LANGUAGES, type Language } from "../src/languages";

/**
 * Every screen in every UI language, at 1280x800 and at the smallest window the app allows:
 * nothing scrolls sideways, no control or label is cut, no `{placeholder}` is left, no English
 * text is left in another language, and `<html lang>` follows the choice.
 *
 * Whether a text fits is measured on Windows only: the app runs there, in Segoe UI, and the wider
 * font of another system cuts texts that fit. The other checks run everywhere.
 *
 * One page is reused for the whole file. `MSD_LANG_SHOTS=<folder>` also saves a picture of each
 * stop at both sizes, for a person to look at.
 */

type Size = { width: number; height: number };

const nativeWindow = (
  JSON.parse(readFileSync(new URL("../../src-tauri/tauri.conf.json", import.meta.url), "utf8")) as {
    app: { windows: Array<{ minWidth: number; minHeight: number }> };
  }
).app.windows[0];
const WIDE: Size = { width: 1280, height: 800 };
const SIZES: Size[] = [WIDE, { width: nativeWindow.minWidth, height: nativeWindow.minHeight }];
const SHOTS = process.env.MSD_LANG_SHOTS;
const WINDOWS_FONTS = process.platform === "win32";

test.describe.configure({ mode: "default" });

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await browser.newPage({ viewport: WIDE, colorScheme: "light", reducedMotion: "reduce" });
  page.setDefaultTimeout(20_000);
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await page.locator("#root *").first().waitFor({ timeout: 60_000 });
});

test.afterAll(async () => {
  await page?.close();
});

/** A fresh profile in one language, in the light theme, on the first onboarding step. */
async function start(language: Language) {
  await page.setViewportSize(WIDE);
  await page.evaluate((code) => {
    window.sessionStorage.clear();
    window.localStorage.clear();
    window.localStorage.setItem("ms_desktop_language", code);
    window.localStorage.setItem("ms_desktop_theme", "light");
    window.localStorage.setItem("ms_mock_settings", JSON.stringify({ language: code, theme: "light" }));
  }, language);
  await page.reload({ waitUntil: "domcontentloaded" });
}

/** Emits an event on the preview's mock bus (dev server only), as the Rust core would. */
async function emit(name: string, payload: Record<string, unknown>) {
  await page.evaluate(
    async ([eventName, event]) => {
      const loaded = performance
        .getEntriesByType("resource")
        .map((entry) => entry.name)
        .filter((url) => new URL(url).pathname === "/src/ipc/mock.ts");
      const mock = await import(/* @vite-ignore */ loaded[loaded.length - 1] ?? "/src/ipc/mock.ts");
      mock.mockEmit(eventName, event);
    },
    [name, payload] as const,
  );
}

type Values = Record<string, string>;

/** English on purpose: the sample transcript, the question this test asks, an assistant's name. */
const ENGLISH_ON_PURPOSE = new Set(["Every answer shows where it was said.", "Where was it said?", "Continue"]);

/** Texts that exist in the English catalogs and not in this language's: on screen they are a leak. */
function englishOnly(language: Language): string[] {
  if (language === "en") {
    return [];
  }
  const own = new Set([...Object.values(catalogs[language] as Values), ...Object.values(shellCatalogs[language] as Values)]);
  const english = [...Object.values(catalogs.en as Values), ...Object.values(shellCatalogs.en as Values)];
  return [...new Set(english)].filter(
    (text) => !own.has(text) && !ENGLISH_ON_PURPOSE.has(text) && !text.includes("{") && /[a-z]{3}/.test(text),
  );
}

/** Runs in the page: what a person would see as broken, as readable lines. */
function inspect({ language, english, fonts }: { language: string; english: string[]; fonts: boolean }): string[] {
  const found = new Set<string>();
  const unfit = new Set<string>();
  const leaks = new Set(english);
  const root = document.scrollingElement ?? document.documentElement;
  const show = (text: string) => `"${text.trim().replace(/\s+/g, " ").slice(0, 90)}"`;

  if (document.documentElement.lang !== language) {
    found.add(`html lang is "${document.documentElement.lang}"`);
  }
  if (root.scrollWidth - root.clientWidth > 1) {
    unfit.add(`the page scrolls sideways by ${root.scrollWidth - root.clientWidth}px`);
  }

  /** Hidden, or there for screen readers only. */
  const isUnseen = (element: Element) => {
    if (!element.checkVisibility({ opacityProperty: true, visibilityProperty: true })) {
      return true;
    }
    for (let node: Element | null = element; node && node !== document.body; node = node.parentElement) {
      const box = node.getBoundingClientRect();
      const style = getComputedStyle(node);
      if (style.position === "absolute" && box.width <= 1 && box.height <= 1) {
        return true;
      }
    }
    return false;
  };
  const isCode = (element: Element) => element.closest("pre, code, kbd") !== null;

  for (const element of document.body.querySelectorAll<HTMLElement>("*")) {
    if (element.matches("script, style, svg, svg *, input, textarea") || isCode(element) || isUnseen(element)) {
      continue;
    }
    const style = getComputedStyle(element);
    const text = element.innerText ?? "";
    const wide = element.scrollWidth - element.clientWidth;
    if (text.trim() && wide > 1 && element.clientWidth > 1) {
      if (style.overflowX === "auto" || style.overflowX === "scroll") {
        unfit.add(`a part scrolls sideways by ${wide}px: ${show(text)}`);
      } else if (style.overflowX !== "visible" || style.textOverflow === "ellipsis") {
        unfit.add(`cut by ${wide}px: ${show(text)}`);
      }
    }
    // An ellipsis starts at the content box: text that only reaches into the padding (a table header)
    // leaves scrollWidth unchanged, and a quarter of a pixel is enough to lose two letters.
    if (text.trim() && style.textOverflow === "ellipsis" && style.overflowX !== "visible") {
      const inside = document.createRange();
      inside.selectNodeContents(element);
      const room = element.getBoundingClientRect().right - parseFloat(style.paddingRight) - parseFloat(style.borderRightWidth);
      const over = inside.getBoundingClientRect().right - room;
      if (over > 0.1) {
        unfit.add(`cut by ${over.toFixed(1)}px at its padding: ${show(text)}`);
      }
    }
    const lines = style.getPropertyValue("-webkit-line-clamp");
    if (text.trim() && lines && lines !== "none" && element.scrollHeight - element.clientHeight > 1) {
      unfit.add(`cut after ${lines} line(s): ${show(text)}`);
    }
  }

  // Text that runs out of its button, tab, menu item, option or badge, or out of the window.
  const controls =
    'button, a, [role="button"], [role="tab"], [role="menuitem"], [role="option"], [role="combobox"], [class*="astryx-badge"], [class*="astryx-button"]';
  const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = texts.nextNode(); node; node = texts.nextNode()) {
    const parent = node.parentElement;
    const text = node.textContent ?? "";
    if (!parent || !text.trim() || parent.closest("script, style, svg, textarea") || isCode(parent) || isUnseen(parent)) {
      continue;
    }
    if (/[{}]/.test(text)) {
      found.add(`placeholder left: ${show(text)}`);
    }
    if (leaks.has(text.trim())) {
      found.add(`English text left: ${show(text)}`);
    }
    const range = document.createRange();
    range.selectNodeContents(node);
    const box = range.getBoundingClientRect();
    const control = parent.closest(controls)?.getBoundingClientRect();
    if (control && (box.right > control.right + 1 || box.left < control.left - 1 || box.bottom > control.bottom + 2)) {
      unfit.add(`runs out of its control: ${show(text)}`);
    }
    if (box.right > window.innerWidth + 1) {
      unfit.add(`runs out of the window: ${show(text)}`);
    }
    // A word that starts on one line and ends on the next. Paths and addresses may break anywhere.
    if (range.getClientRects().length > 1 && !/[\\/]/.test(text)) {
      const lineOf = (index: number) => {
        range.setStart(node, index);
        range.setEnd(node, index + 1);
        return Math.round([...range.getClientRects()].pop()?.top ?? 0);
      };
      for (const word of text.matchAll(/[\p{L}\p{N}]{4,}/gu)) {
        if (lineOf(word.index) !== lineOf(word.index + word[0].length - 1)) {
          unfit.add(`broken inside a word: ${show(word[0])}`);
        }
      }
    }
  }

  for (const name of ["aria-label", "placeholder", "title", "alt"]) {
    for (const element of document.body.querySelectorAll(`[${name}]`)) {
      const value = element.getAttribute(name) ?? "";
      if (/[{}]/.test(value)) {
        found.add(`placeholder left in ${name}: ${show(value)}`);
      }
      if (leaks.has(value.trim())) {
        found.add(`English text left in ${name}: ${show(value)}`);
      }
    }
  }
  return fonts ? [...found, ...unfit] : [...found];
}

/** Matches a label by the text before its `{name}`; French writes no-break spaces inside « ». */
function startOf(template: string): RegExp {
  return new RegExp(`^${template.split("{name}")[0].trim().replace(/\s+/g, "\\s+")}`);
}

for (const { code, englishName } of LANGUAGES) {
  test(`${englishName}: every screen fits and is translated`, async () => {
    test.setTimeout(240_000);
    const s: ShellStrings = shellCatalogs[code];
    const copy: Copy = catalogs[code];
    const english = englishOnly(code);

    const press = (name: string) => page.getByRole("button", { name, exact: true }).first().click();
    const heading = (name: string, level: number) =>
      expect(page.getByRole("heading", { name, exact: true, level }).first()).toBeVisible();

    /** Looks at what is on screen at both sizes. */
    async function look(where: string) {
      for (const size of SIZES) {
        await page.setViewportSize(size);
        await page.evaluate(
          () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(null)))),
        );
        // Soft, so one run reports every screen of the language.
        const problems = await page.evaluate(inspect, { language: code, english, fonts: WINDOWS_FONTS });
        expect.soft(problems, `${where} at ${size.width}x${size.height}`).toEqual([]);
        if (SHOTS) {
          mkdirSync(SHOTS, { recursive: true });
          const name = `${code}-${where.toLowerCase().replace(/[^a-z0-9]+/g, "-")}${size === WIDE ? "" : "-small"}`;
          await page.screenshot({ path: join(SHOTS, `${name}.png`) });
        }
      }
      await page.setViewportSize(WIDE);
    }

    await start(code);
    await heading(s.obWelcomeTitle, 2);
    await expect(page.getByRole("button", { name: s.obChange, exact: true })).toBeVisible();
    await look("Onboarding");
    await press(s.obChange);
    await expect(page.getByRole("radiogroup", { name: s.obSetupLabel })).toBeVisible();
    await look("Onboarding setup choice");
    await press(s.obStartAction);
    await heading(s.obAddTitle, 2);
    await press(s.obSample);
    await expect(page.getByText(s.obAddedMany.replace("{n}", "2"))).toBeVisible();
    await look("Onboarding add");
    await press(s.obNext);
    await expect(page.getByText(s.obAskReady)).toBeVisible();
    await expect(page.getByText(s.obAskSuggested)).toBeVisible();
    await look("Onboarding ask");
    await press(s.obHomeAction);

    // The navigation says what this language's catalog says, in the app's order.
    const nav: string[] = [
      s.navHome,
      s.navAdd,
      s.navSearch,
      s.navAsk,
      s.navChatbot,
      s.navLibraries,
      s.navConnect,
      s.navComponents,
      s.navHelp,
      s.navSettings,
    ];
    await heading(s.homeTitle, 1);
    const shown = await page.getByRole("navigation").getByRole("button").allInnerTexts();
    expect(shown.map((text) => text.trim()).filter((text) => nav.includes(text))).toEqual(nav);
    await look("Home");

    await press(s.navAdd);
    await heading(copy.addTitle, 1);
    await look("Add");
    // A file that is not a transcript, and one that looks like the sample.
    await page.evaluate(() => window.localStorage.setItem("ms_mock_near_duplicate", "1"));
    await page.locator('input[type="file"]').setInputFiles([
      { name: "report.pdf", mimeType: "application/pdf", buffer: Buffer.from("x") },
      { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("x") },
    ]);
    await expect(page.getByText("report.pdf").first()).toBeVisible();
    await look("Add results");

    await press(s.navSearch);
    await page.getByRole("searchbox", { name: copy.searchLabel }).fill("kept");
    await expect(page.getByText("We kept the words as they were said.").first()).toBeVisible();
    await look("Search");
    await page.getByRole("switch", { name: copy.searchLab }).click();
    await look("Search details");

    await press(s.navAsk);
    await heading(copy.askTitle, 1);
    await look("Ask");
    await page.getByRole("textbox", { name: copy.askLabel }).fill("Where was it said?");
    await page.getByRole("textbox", { name: copy.askLabel }).press("Enter");
    await expect(page.getByRole("button", { name: copy.askAgain, exact: true })).toBeVisible();
    await look("Ask answered");

    await press(s.navChatbot);
    await heading(copy.chatbotTitle, 1);
    await look("Chat profile");

    await press(s.navLibraries);
    await heading(copy.librariesTitle, 1);
    await look("Libraries");
    await page.getByRole("button", { name: startOf(copy.librariesActionsFor) }).last().click();
    await expect(page.getByRole("menuitem").first()).toBeVisible();
    await look("Libraries menu");
    await page.keyboard.press("Escape");
    await press("Sample interview");
    await heading("Sample interview", 1);
    await look("Reader");

    await press(s.navConnect);
    await heading(copy.connectTitle, 1);
    await look("Connect");
    await press(copy.connectShowChange);
    await expect(page.getByRole("button", { name: copy.connectHideChange, exact: true })).toBeVisible();
    await look("Connect change");
    await page.getByRole("main").getByRole("button", { name: copy.connectStep1, exact: true }).first().click();
    await expect(page.getByRole("dialog")).toBeVisible();
    await look("Connect consent");
    await page.getByRole("dialog").getByRole("button", { name: copy.connectCancel, exact: true }).click();
    await press(copy.connectMore);
    await heading(copy.connectMore, 2);
    await look("Connect more");

    await press(s.navComponents);
    await heading(s.compTitle, 1);
    await look("Components");
    await page.getByRole("button", { name: startOf(s.compMoreActions) }).first().click();
    await expect(page.getByRole("menuitem").first()).toBeVisible();
    await look("Components menu");
    await page.keyboard.press("Escape");
    // The states with the longest texts and the most buttons.
    const MB = 1024 * 1024;
    const part = { received: 133 * MB, total: 310 * MB, progress: 43 };
    await emit("components://progress", { id: "embed", status: "downloading", ...part, speed_bps: 12 * MB, eta_secs: 4_000 });
    await emit("components://progress", { id: "answers", status: "failed", ...part, error_kind: "disk_full" });
    await emit("components://progress", { id: "rerank", status: "waiting", ...part, error_kind: "offline" });
    await expect(page.getByRole("button", { name: s.compTurnOnline, exact: true })).toBeVisible();
    await look("Components states");

    await press(s.navHelp);
    await heading(copy.helpTitle, 1);
    await look("Help");

    await press(s.navSettings);
    await heading(s.setTitle, 1);
    await look("Settings");
    const sections: Array<[string, string]> = [
      ["updates", copy.updTitle],
      ["answers", s.setAnswers],
      ["storage", s.setStorage],
      ["network", s.setNetwork],
      ["privacy", s.setPrivacy],
      ["advanced", s.setAdvanced],
      ["about", s.setAbout],
    ];
    const list = page.getByRole("list", { name: s.setSections });
    for (const [id, label] of sections) {
      await list.getByRole("button", { name: label, exact: true }).click();
      await heading(label, 2);
      if (id === "advanced") {
        await page.getByRole("switch", { name: s.setAdvancedToggle }).click();
        await expect(page.getByText(s.advModel, { exact: true }).first()).toBeVisible();
      }
      await look(`Settings ${id}`);
    }

    await list.getByRole("button", { name: s.setHelpRepair, exact: true }).click();
    await look("Settings help");
    await press(s.setOpenRepair);
    await heading(s.repTitle, 1);
    await look("Repair");

    await page.evaluate(() => {
      window.localStorage.setItem("ms_mock_update", "ready");
      window.localStorage.setItem("ms_mock_notice", "catalog_restored");
      window.localStorage.setItem("ms_mock_safe_mode", "1");
    });
    await page.reload({ waitUntil: "domcontentloaded" });
    await expect(page.getByRole("button", { name: s.navHome, exact: true })).toBeVisible();
    await look("Notices");
  });
}

/**
 * The first start on a German Windows: nothing is stored yet, and every part of the app reads the
 * same language. The sample library once got its English name, because it was read too early.
 */
test("the first start follows Windows, down to the name of the sample library", async ({ browser }) => {
  const context = await browser.newContext({ locale: "de-DE", viewport: WIDE });
  const first = await context.newPage();
  first.setDefaultTimeout(20_000);
  const s = shellCatalogs.de;
  const press = (name: string) => first.getByRole("button", { name, exact: true }).first().click();
  await first.goto("/", { waitUntil: "domcontentloaded" });
  await expect(first.getByRole("heading", { name: s.obWelcomeTitle, exact: true })).toBeVisible({ timeout: 60_000 });
  expect(await first.evaluate(() => document.documentElement.lang)).toBe("de");
  await press(s.obStartAction);
  await press(s.obSample);
  await expect(first.getByText(s.obAddedMany.replace("{n}", "2"))).toBeVisible();
  await press(s.obNext);
  await press(s.obHomeAction);
  await press(s.navLibraries);
  await expect(first.getByText(catalogs.de.sampleLibraryName, { exact: true }).first()).toBeVisible();
  await expect(first.getByText(catalogs.en.sampleLibraryName, { exact: true })).toHaveCount(0);
  await context.close();
});
