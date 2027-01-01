import { expect, test, type Page } from "@playwright/test";

/**
 * Final review fixes (24 Dec): what the person sees when nothing matches, when no answer model
 * is ready, when an answer is refused, offline mode, the Greek defaults and the copy buttons.
 * The mock answers with the core's own texts (src/ipc/core-text.ts, pinned by a Rust test).
 */

type OpenOptions = { language?: "en" | "el"; seed?: Record<string, string> };

async function open(page: Page, options: OpenOptions = {}) {
  await page.addInitScript(
    ({ language, seed }) => {
      if (window.sessionStorage.getItem("ms_final_init")) {
        return;
      }
      window.sessionStorage.setItem("ms_final_init", "1");
      window.localStorage.clear();
      window.localStorage.setItem("ms_desktop_language", language);
      window.localStorage.setItem("ms_desktop_onboarded", "1");
      for (const [key, value] of Object.entries(seed)) {
        window.localStorage.setItem(key, value);
      }
    },
    { language: options.language ?? "en", seed: options.seed ?? {} },
  );
  await page.goto("/");
  await expect(page.locator("#root *").first()).toBeVisible({ timeout: 60_000 });
}

async function nav(page: Page, label: string) {
  await page.getByRole("button", { name: label, exact: true }).first().click();
}

async function loadSample(page: Page, language: "en" | "el" = "en") {
  await nav(page, language === "el" ? "Προσθήκη" : "Add transcripts");
  await page.getByRole("button", { name: language === "el" ? "Δοκίμασε τη βιβλιοθήκη-δείγμα" : "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
}

test("nothing matched: the person sees a hint, never the note written for an assistant", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Search");
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("zebra quokka");
  await expect(page.getByText("Your transcripts may not cover this.").first()).toBeVisible();
  await expect(page.getByText(/Tell the user/)).toHaveCount(0);
});

test("a second reading that answers first never leaves the earlier question's results", async ({ page }) => {
  await open(page, { seed: { ms_mock_quick_search_late_ms: "1" } });
  await nav(page, "Add transcripts");
  await page
    .getByRole("textbox", { name: "Paste a transcript" })
    .fill("# Team call\n[00:05] Speaker 1: Hello everyone.\n[01:10] Speaker 2: Budget review comes next.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  await expect(page.getByText("2 passages · ready to search").first()).toBeVisible();
  await nav(page, "Search");
  const box = page.getByRole("searchbox", { name: "Search transcripts" });
  await box.fill("hello");
  await expect(page.getByText("Hello everyone.")).toBeVisible();
  // The app said it has no reranker, and rests from asking for one for a minute.
  await page.clock.install();
  await page.clock.fastForward(61_000);
  await page.evaluate(() => window.localStorage.setItem("ms_mock_quick_search_late_ms", "600000"));
  await box.fill("budget");
  await page.clock.runFor(2_000);
  await expect(page.getByText("Budget review comes next.")).toBeVisible();
  await expect(page.getByText("Hello everyone.")).toHaveCount(0);
});

test("no answer model: Ask says why, offers Search and the downloads, and a question gets Search instead", async ({ page }) => {
  await open(page, { seed: { ms_mock_no_model: "1" } });
  await loadSample(page);
  await nav(page, "Ask");
  await expect(page.getByText("Answers need a download. Search works now.")).toBeVisible();
  await expect(page.getByText(/getting ready/)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Show downloads" })).toBeVisible();
  const box = page.getByRole("textbox", { name: "Ask about your transcripts" });
  await box.fill("Where was it said?");
  await box.press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Answers need a download. Search works now." })).toHaveCount(1);
  await page.getByRole("button", { name: "Search instead" }).click();
  await expect(page.getByRole("searchbox", { name: "Search transcripts" })).toHaveValue("Where was it said?");
  await nav(page, "Ask");
  await page.getByRole("button", { name: "Show downloads" }).click();
  await expect(page.getByRole("heading", { name: "Components", level: 1 })).toBeVisible();
});

test("a refused question offers Search instead with the question filled in", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  const box = page.getByRole("textbox", { name: "Ask about your transcripts" });
  await box.fill("Who won the football final?");
  await box.press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Your transcripts don't cover this." })).toBeVisible();
  await page.getByRole("button", { name: "Search instead" }).click();
  await expect(page.getByRole("searchbox", { name: "Search transcripts" })).toHaveValue("Who won the football final?");
});

test("an answer can be asked again or searched for instead", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  const box = page.getByRole("textbox", { name: "Ask about your transcripts" });
  await box.fill("What about pricing?");
  await box.press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Pricing stays the same" }).first()).toBeVisible();
  await page.getByRole("button", { name: "Ask again" }).click();
  await expect(page.getByRole("paragraph").filter({ hasText: "Pricing stays the same" })).toHaveCount(2);
  await page.getByRole("button", { name: "Search for this instead" }).first().click();
  await expect(page.getByRole("searchbox", { name: "Search transcripts" })).toHaveValue("What about pricing?");
});

test("the banner about a missing model comes when the start has settled", async ({ page }) => {
  await open(page, { seed: { ms_mock_no_model: "1", ms_mock_starting: "1" } });
  await loadSample(page);
  await nav(page, "Ask");
  await expect(page.getByRole("textbox", { name: "Ask about your transcripts" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show downloads" })).toHaveCount(0);
  await page.evaluate(() => window.localStorage.removeItem("ms_mock_starting"));
  await expect(page.getByRole("button", { name: "Show downloads" })).toBeVisible({ timeout: 15_000 });
});

test("deleting all chats asks first", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  const box = page.getByRole("textbox", { name: "Ask about your transcripts" });
  await box.fill("What about pricing?");
  await box.press("Enter");
  await expect(page.getByRole("button", { name: "Ask again" })).toBeVisible();
  const remove = page.getByRole("button", { name: "Delete all chats", exact: true });
  const recent = page.getByRole("list", { name: "Recent questions" });
  await remove.click();
  const dialog = page.getByRole("alertdialog", { name: "Delete all chats?" });
  await expect(dialog).toContainText("Backups keep their copy.");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(recent).toContainText("What about pricing?");
  await remove.click();
  await dialog.getByRole("button", { name: "Delete all chats" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(recent).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Ask again" })).toHaveCount(0);
});

test("offline mode: the panel says so and turns it off; downloads then move again", async ({ page }) => {
  await open(page, { seed: { ms_mock_settings: JSON.stringify({ offline: true, onboarded: true }) } });
  await nav(page, "Components");
  await expect(page.getByText("Offline mode is on. Downloads wait until you turn it off. Search still works.")).toBeVisible();
  await expect(page.getByText("Offline mode is on", { exact: true }).first()).toBeVisible();
  await page.getByRole("button", { name: "Turn off offline mode" }).first().click();
  await expect(page.getByText("Offline mode is on. Downloads wait until you turn it off. Search still works.")).toHaveCount(0);
});

test("Greek: the default chat profile, its starters and the built-in library are Greek", async ({ page }) => {
  await open(page, { language: "el" });
  await loadSample(page, "el");
  await nav(page, "Ερώτηση");
  await expect(page.getByRole("combobox", { name: "Προφίλ συνομιλίας" })).toContainText("Ρώτα τις απομαγνητοφωνήσεις μου");
  await expect(page.getByText("Ask my transcripts")).toHaveCount(0);
  await expect(page.getByText("Where was it said?")).toHaveCount(0);
  await expect(page.getByText(/Ποια είναι τα κύρια σημεία του «/).first()).toBeVisible();
  await nav(page, "Βιβλιοθήκες");
  await expect(page.getByText("All transcripts")).toHaveCount(0);
});

test("Connect's code blocks copy with the app's copy button and its hover fill", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Connect");
  await page.getByRole("button", { name: "More assistants", exact: true }).click();
  await page.getByRole("button", { name: "Show the entry" }).click();
  const copy = page.getByRole("button", { name: "Copy code" }).first();
  await expect(copy).toBeVisible();
  await copy.hover();
  await expect(copy).toHaveCSS("background-color", "rgb(255, 138, 92)");
  await expect(copy).toHaveCSS("color", "rgb(29, 27, 22)");
});
