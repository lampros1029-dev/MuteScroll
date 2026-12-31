import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";

const GB = 1024 * 1024 * 1024;
const MB = 1024 * 1024;

/** Fresh profile, English, light. */
async function fresh(page: Page, options: { language?: "en" | "el"; onboarded?: boolean } = {}) {
  await page.addInitScript(
    ([language, onboarded]) => {
      if (window.sessionStorage.getItem("ms_e2e_seeded")) {
        return;
      }
      window.sessionStorage.setItem("ms_e2e_seeded", "1");
      window.localStorage.clear();
      window.localStorage.setItem("ms_desktop_language", language);
      if (onboarded) {
        window.localStorage.setItem("ms_desktop_onboarded", "1");
      }
    },
    [options.language ?? "en", options.onboarded ?? false] as const,
  );
  // A cold dev server re-optimizes dependencies and reloads the first page.
  for (let attempt = 0; ; attempt += 1) {
    try {
      await page.goto("/", { waitUntil: "domcontentloaded" });
      await page.locator("#root *").first().waitFor({ timeout: 60_000 });
      return;
    } catch (error) {
      if (attempt >= 2) {
        throw error;
      }
    }
  }
}

async function finishOnboarding(page: Page) {
  await expect(page.getByRole("heading", { name: "Welcome", level: 2 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Skip for now" })).toHaveCount(0);
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await page.getByRole("button", { name: "Skip for now" }).click();
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
}

/** Emits an event on the preview's mock bus (dev server only), as the Rust core would. */
async function emitEvent(page: Page, name: string, payload: Record<string, unknown>) {
  await page.evaluate(
    async ([eventName, event]) => {
      // The same module instance the app loaded (after a hot update its URL carries `?t=`).
      const loaded = performance
        .getEntriesByType("resource")
        .map((entry) => entry.name)
        .filter((name) => new URL(name).pathname === "/src/ipc/mock.ts");
      const url = loaded[loaded.length - 1] ?? "/src/ipc/mock.ts";
      const mock = await import(/* @vite-ignore */ url);
      mock.mockEmit(eventName, event);
    },
    [name, payload] as const,
  );
}

/** Emits a `components://progress` event (lane L2's `ComponentProgress`). */
async function emitProgress(page: Page, payload: Record<string, unknown>) {
  await emitEvent(page, "components://progress", payload);
}

async function noHorizontalScroll(page: Page) {
  const overflow = await page.evaluate(() => {
    const doc = document.scrollingElement ?? document.documentElement;
    return doc.scrollWidth - doc.clientWidth;
  });
  expect(overflow).toBeLessThanOrEqual(1);
}

async function seriousAxe(page: Page) {
  const results = await new AxeBuilder({ page }).analyze();
  return results.violations
    .filter((item) => item.impact === "serious" || item.impact === "critical")
    .map((item) => `${item.id}: ${item.nodes.map((node) => node.target.join(" ")).join(", ")}`);
}

test("onboarding: Welcome with the hardware card, Start, sample library, then Search", async ({ page }) => {
  await fresh(page);
  await expect(page.getByRole("heading", { name: "MuteScroll Desktop", level: 1 })).toBeVisible();
  await expect(page.getByText("Ask your transcripts. Every answer shows where it was said.")).toBeVisible();
  await expect(page.getByText("Your transcripts stay on this PC unless you connect an assistant.")).toBeVisible();
  await expect(page.getByText(/^This PC: 16 GB memory/)).toBeVisible();
  await expect(page.getByText(/^Search works now; chat after a .+ download\.$/)).toBeVisible();
  await expect(page.getByText("By starting, you accept the MuteScroll Desktop license.")).toBeVisible();
  await page.getByRole("button", { name: "Read the license" }).click();
  await expect(page.getByRole("dialog", { name: "MuteScroll Desktop license" })).toContainText(
    "PolyForm Noncommercial License 1.0.0",
  );
  await page.getByRole("button", { name: "Close", exact: true }).last().click();
  await page.getByRole("button", { name: "Change" }).click();
  await expect(page.getByRole("radiogroup", { name: "Setup" })).toBeVisible();
  await page.getByRole("button", { name: "Start", exact: true }).click();

  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await expect(page.getByText(/^Setting up · .+ of .+$/)).toBeVisible();
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("2 transcripts are ready to search.")).toBeVisible();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("Your library is ready to search.")).toBeVisible();
  // Ask your library: a focused search box and suggested searches from the library's own words.
  await expect(page.getByRole("searchbox", { name: "Search your transcripts" })).toBeFocused();
  await expect(page.getByRole("button", { name: "Search for pricing" })).toBeVisible();
  await page.getByRole("button", { name: "Search for pricing" }).click();
  await expect(page.getByText(/^Pricing stays the same/).first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Open at 15:06" })).toBeVisible();
  await page.getByRole("button", { name: "Search your library" }).click();
  await expect(page.getByRole("searchbox", { name: "Search transcripts" })).toBeVisible();
  await page.getByRole("button", { name: "Home" }).click();
  await expect(page.getByText("Your transcripts stay on this PC unless you connect an assistant.")).toBeVisible();
});

test("onboarding: a found passage opens the Reader at that second", async ({ page }) => {
  await fresh(page);
  await page.getByRole("button", { name: "Download later" }).click();
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("2 transcripts are ready to search.")).toBeVisible();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("searchbox", { name: "Search your transcripts" }).fill("kept");
  await expect(page.getByText("We kept the words as they were said.").first()).toBeVisible();
  await page.getByRole("button", { name: "Open at 12:34" }).click();
  await expect(page.getByRole("heading", { name: "Sample interview", level: 1 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Libraries", exact: true })).toHaveAttribute("aria-current", "page");
  // Onboarding is finished: a reload opens the app frame, not Welcome.
  await page.reload();
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
});

test("a mutescroll-desktop:// link opens the Reader at the line", async ({ page }) => {
  await fresh(page, { onboarded: true });
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
  await emitEvent(page, "app://navigate", { transcript: "sample-en", t: 754 });
  await expect(page.getByRole("heading", { name: "Sample interview", level: 1 })).toBeVisible();
  await expect(page.getByText(/12:34/).first()).toBeVisible();
});

/** The language picker is a Selector; `label` is its name in the language that is on screen. */
async function pickLanguage(page: Page, label: string, language: string) {
  await page.getByRole("combobox", { name: label }).click();
  await page.getByRole("option", { name: language, exact: true }).click();
}

test("onboarding resumes at the same step and switches to Greek", async ({ page }) => {
  await fresh(page);
  await page.getByRole("button", { name: "Download later" }).click();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await page.reload();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await pickLanguage(page, "Language", "Ελληνικά");
  await expect(page.locator("html")).toHaveAttribute("lang", "el");
  await expect(page.getByRole("heading", { name: "Πρόσθεσε απομαγνητοφωνήσεις", level: 2 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Δοκίμασε τη βιβλιοθήκη-δείγμα" })).toBeVisible();
  await page.getByRole("button", { name: "Πίσω" }).click();
  await expect(page.getByText(/^Αυτός ο υπολογιστής: 16 GB μνήμη/)).toBeVisible();
  await pickLanguage(page, "Γλώσσα", "English");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
});

test("core path: sample library, search, ask, connect", async ({ page }) => {
  await fresh(page);
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
  await page.getByRole("button", { name: "Search", exact: true }).first().click();
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("kept");
  await expect(page.getByText("We kept the words as they were said.").first()).toBeVisible();
  await page.getByRole("button", { name: "Ask", exact: true }).first().click();
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Where was it said?");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
  await expect(page.getByText(/every answer shows where it was said/i).first()).toBeVisible();
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Connect an assistant" }).first()).toBeVisible();
});

test("components panel: download, pause, resume, cancel and live progress events", async ({ page }) => {
  await fresh(page, { onboarded: true });
  await page.getByRole("button", { name: "Components" }).click();
  await expect(page.getByRole("heading", { name: "Components", level: 1 })).toBeVisible();
  await expect(page.getByText("Meaning search").first()).toBeVisible();
  await expect(page.getByText("Answer model · starter").first()).toBeVisible();

  // Live event in the shape lane L2 emits (api.rs ComponentProgress).
  await emitProgress(page, {
    id: "embed",
    status: "downloading",
    received: Math.round(0.43 * 310 * MB),
    total: 310 * MB,
    progress: 43,
    speed_bps: Math.round(12.4 * MB),
    eta_secs: 70,
  });
  await expect(page.getByText("Downloading 43% · 12.4 MB/s · 1 min 10 s left")).toBeVisible();
  await expect(page.getByText(/^Setting up · .+ of .+ · .+ left$/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Pause all" })).toBeVisible();
  await emitProgress(page, { id: "embed", status: "failed", received: 0, total: 310 * MB, error: "The download source didn't respond." });
  await expect(page.getByText("Failed: The download source didn't respond.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry" })).toBeVisible();

  // The mock's own queue: start, pause, resume, cancel.
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByText(/^Downloading \d+%/).first()).toBeVisible();
  await page.getByRole("button", { name: "Pause", exact: true }).first().click();
  await expect(page.getByText(/^Paused/).first()).toBeVisible();
  await page.getByRole("button", { name: "Resume", exact: true }).first().click();
  await expect(page.getByText(/^(Downloading \d+%|Verifying…|Ready)/).first()).toBeVisible();
  await expect(page.getByText("Ready", { exact: true }).first()).toBeVisible({ timeout: 15_000 });
  await page.getByRole("button", { name: "More actions for Meaning search" }).click();
  // Layers position with Astryx's @position-try rules from the static sheet, not an inline <style>.
  const slideRules = await page.evaluate(() => {
    const marker = document.getElementById("astryx-layer-slide-rules");
    const rules = [...document.styleSheets].flatMap((sheet) => {
      try {
        return [...sheet.cssRules].map((rule) => rule.cssText);
      } catch {
        return [];
      }
    });
    return {
      marker: marker?.tagName ?? null,
      inlineStyle: document.querySelectorAll("style#astryx-layer-slide-rules").length,
      positionTry: rules.some((text) => text.startsWith("@position-try --astryx-layer-slide-below-same")),
    };
  });
  expect(slideRules).toEqual({ marker: "META", inlineStyle: 0, positionTry: true });
  await page.getByRole("menuitem", { name: "Verify" }).click();
  await expect(page.getByText("Meaning search: the file matches its fingerprint.")).toBeVisible();
  // Moving files needs the app's own folder dialog; the preview says so instead of failing silently.
  await page.getByRole("button", { name: "Move to another drive" }).click();
  await expect(page.getByText("Moving the files and importing a model file work in the MuteScroll Desktop app.")).toBeVisible();
});

test("settings: theme, language, and the Advanced toggle with model selection", async ({ page }) => {
  await fresh(page, { onboarded: true });
  await page.keyboard.press("Control+,");
  await expect(page.getByRole("heading", { name: "Settings", level: 1 })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Answer model" })).toHaveCount(0);
  // settings-sidebar: one section at a time; model selection only behind the Advanced toggle.
  await page.getByRole("button", { name: "Advanced", exact: true }).click();
  await expect(page.getByRole("button", { name: "Advanced", exact: true })).toHaveAttribute("aria-current", "page");
  await page.getByRole("switch", { name: "Show advanced settings" }).check();
  await expect(page.getByRole("combobox", { name: "Answer model" })).toBeVisible();
  await page.getByRole("button", { name: "General", exact: true }).click();
  await page.getByRole("radio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("radio", { name: "Light" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.getByRole("button", { name: "Network", exact: true }).click();
  await page.getByRole("textbox", { name: "Proxy" }).fill("proxy.example:8080");
  await page.getByRole("button", { name: "Save proxy" }).click();
  await expect(page.getByText(/^Use an address that starts with http:\/\/, https:\/\/ or socks5:\/\//).first()).toBeVisible();
  await page.getByRole("textbox", { name: "Proxy" }).fill("http://proxy.example:8080");
  await page.getByRole("button", { name: "Save proxy" }).click();
  await expect(page.getByText("Proxy saved on this PC.").first()).toBeVisible();
  await page.getByRole("button", { name: "General", exact: true }).click();
  await pickLanguage(page, "Language", "Ελληνικά");
  await expect(page.getByRole("heading", { name: "Ρυθμίσεις", level: 1 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Αρχική" })).toBeVisible();
  // Astryx's own strings switch too (its shipped el-GR catalog).
  await expect(page.getByRole("link", { name: "Μετάβαση στο περιεχόμενο" })).toHaveCount(1);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "el");
  await expect(page.getByRole("heading", { name: "Οι απομαγνητοφωνήσεις σου, σε αυτόν τον υπολογιστή" })).toBeVisible();
});

test("keyboard shortcuts and Repair confirmations", async ({ page }) => {
  await fresh(page, { onboarded: true });
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
  // Status footer: state in words next to each dot.
  const footer = page.getByRole("status", { name: "Status" });
  await expect(footer).toContainText("Search works on this PC");
  // Nobody asked for the answer model here, so the footer does not speak of answers.
  await expect(footer).not.toContainText("Answers");
  // Skip to content (AppShell's own link): the first Tab stop moves focus to the one main landmark.
  await expect(page.getByRole("main")).toHaveCount(1);
  await page.keyboard.press("Tab");
  const skip = page.getByRole("link", { name: "Skip to content" });
  await expect(skip).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("main")).toBeFocused();
  await page.keyboard.press("F1");
  await expect(page.getByRole("heading", { name: "Help", level: 1 })).toBeVisible();
  await page.keyboard.press("Control+o");
  await expect(page.getByRole("button", { name: "Add transcripts" }).first()).toHaveAttribute("aria-current", "page");
  await page.keyboard.press("Control+,");
  await page.getByRole("button", { name: "Help and repair", exact: true }).click();
  await page.getByRole("button", { name: "Open Repair" }).click();
  await expect(page.getByRole("heading", { name: "Repair", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "Run: Reset settings" }).click();
  await expect(page.getByRole("alertdialog", { name: "Reset settings?" })).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Run: Verify files" }).click();
  await expect(page.getByText("Verify files: finished on this PC.").first()).toBeVisible();
});

for (const viewport of [
  { width: 1093, height: 560 },
  { width: 1920, height: 1080 },
]) {
  test(`layout fits ${viewport.width}×${viewport.height} without horizontal scrolling`, async ({ page }) => {
    await page.setViewportSize(viewport);
    await fresh(page);
    await expect(page.getByRole("button", { name: "Start", exact: true })).toBeVisible();
    await noHorizontalScroll(page);
    await page.getByRole("button", { name: "Start", exact: true }).click();
    await page.getByRole("button", { name: "Skip for now" }).click();
    for (const screen of ["Home", "Components", "Settings"]) {
      await page.getByRole("button", { name: screen, exact: true }).click();
      await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
      await noHorizontalScroll(page);
    }
  });
}

test("no serious accessibility problems on the core screens, light and dark", async ({ page }) => {
  await fresh(page);
  await expect(page.getByRole("button", { name: "Start", exact: true })).toBeVisible();
  expect(await seriousAxe(page)).toEqual([]);
  await page.getByRole("button", { name: "Download later" }).click();
  await page.getByRole("button", { name: "Skip for now" }).click();
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    for (const screen of ["Home", "Components", "Settings"]) {
      await page.getByRole("button", { name: screen, exact: true }).click();
      await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
      expect(await seriousAxe(page), `${screen} ${scheme}`).toEqual([]);
    }
  }
});
