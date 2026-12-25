import { expect, test, type Page } from "@playwright/test";

/**
 * Group SH (wave 3): the update banner and Settings → Updates, the new Repair actions, the
 * start self-test's WebView2 prompt, the integrity and data-move notices, the metered-network
 * question and the near-duplicate prompt. The browser preview's mock has a seed for each
 * (src/ipc/mock.ts `ms_mock_*`).
 */

type OpenOptions = { language?: "en" | "el"; seed?: Record<string, string> };

async function open(page: Page, options: OpenOptions = {}) {
  await page.addInitScript(
    ({ language, seed }) => {
      if (window.sessionStorage.getItem("ms_wave3_init")) {
        return;
      }
      window.sessionStorage.setItem("ms_wave3_init", "1");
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

test("a ready update shows a banner with Install now, and Later hides it", async ({ page }) => {
  await open(page, { seed: { ms_mock_update: "ready" } });
  await expect(page.getByText("Version 0.2.0 is ready")).toBeVisible();
  await expect(page.getByRole("button", { name: "Install now" })).toBeVisible();
  await page.getByRole("button", { name: "Later" }).click();
  await expect(page.getByText("Version 0.2.0 is ready")).toHaveCount(0);
});

test("a blocked version says so in Greek and cannot be dismissed", async ({ page }) => {
  await open(page, { language: "el", seed: { ms_mock_update: "blocked" } });
  await expect(page.getByText("Αυτή η έκδοση έχει γνωστό πρόβλημα. Κάνε ενημέρωση τώρα.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Αργότερα" })).toHaveCount(0);
});

test("Settings → Updates: the switch, the version, the last check and Check now", async ({ page }) => {
  await open(page);
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Updates", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Updates", level: 2 })).toBeVisible();
  await expect(page.getByText("0.1.0")).toBeVisible();
  await expect(page.getByText("Never")).toBeVisible();
  await page.getByRole("button", { name: "Check now" }).click();
  await expect(page.getByText("MuteScroll Desktop is up to date.")).toBeVisible();
  await expect(page.getByText("Never")).toHaveCount(0);
  const toggle = page.getByRole("switch", { name: "Check for updates automatically" });
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await expect(page.getByText("Automatic update checks are off.")).toBeVisible();
});

test("Settings: the metered question and the battery switch", async ({ page }) => {
  await open(page);
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Network", exact: true }).click();
  const metered = page.getByRole("switch", { name: "Ask before downloading on a metered connection" });
  await expect(metered).toBeChecked();
  await metered.click();
  await expect(metered).not.toBeChecked();
  await page.getByRole("button", { name: "Answers", exact: true }).click();
  await expect(page.getByRole("switch", { name: "Prepare meaning search on battery" })).not.toBeChecked();
});

test("Repair lists Remove models, Move data and Reinstall previous version, each with its own outcome", async ({ page }) => {
  await open(page);
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Help and repair", exact: true }).click();
  await page.getByRole("button", { name: "Open Repair" }).first().click();
  await expect(page.getByText("Remove models", { exact: true })).toBeVisible();
  await expect(page.getByText("Move data", { exact: true })).toBeVisible();
  await expect(page.getByText("Reinstall previous version", { exact: true })).toBeVisible();
  await expect(page.getByText("No earlier installer is kept on this PC. This opens the releases page.")).toBeVisible();
  await page.getByRole("button", { name: "Run: Remove models" }).click();
  await expect(page.getByRole("alertdialog")).toContainText("Remove the downloaded models?");
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove models" }).click();
  await expect(page.locator("[data-repair-outcome]").filter({ hasText: /^Removed Meaning search, Answer model · starter/ })).toBeVisible();
  await page.getByRole("button", { name: "Run: Move data" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Choose folder" }).click();
  await expect(page.locator("[data-repair-outcome]").filter({ hasText: "MuteScroll Desktop restarts to move your data. This can take a few minutes." })).toBeVisible();
  await page.getByRole("button", { name: "Run: Reinstall previous version" }).click();
  await expect(page.locator("[data-repair-outcome]").filter({ hasText: "No earlier installer was kept on this PC, so the releases page opened in your browser." })).toBeVisible();
});

test("an old WebView2 Runtime gets the prompt with the version and how to update it", async ({ page }) => {
  await open(page, { seed: { ms_mock_webview2: "110.0.1587.41" } });
  await expect(page.getByText("MuteScroll Desktop found a problem at start")).toBeVisible();
  await expect(page.getByText(/WebView2 Runtime 125 or newer\. This PC has 110\.0\.1587\.41\./)).toBeVisible();
  await page.getByRole("button", { name: "Close" }).first().click();
  await expect(page.getByText("MuteScroll Desktop found a problem at start")).toHaveCount(0);
});

test("integrity notices name the backup date, in Greek too", async ({ page }) => {
  await open(page, { language: "el", seed: { ms_mock_notice: "catalog_restored" } });
  await expect(page.getByText(/Επαναφέρθηκε από το αντίγραφο ασφαλείας της 20 Δεκεμβρίου 2026/)).toBeVisible();
});

test("a finished data move says where the data is now", async ({ page }) => {
  await open(page, { seed: { ms_mock_notice: "moved" } });
  await expect(page.getByText("Your data is now in D:\\MuteScroll data.")).toBeVisible();
});

test("a metered connection asks before the download, and Download now starts it", async ({ page }) => {
  await open(page, { seed: { ms_mock_metered: "1" } });
  await nav(page, "Components");
  await expect(page.getByText("This connection is metered", { exact: true })).toBeVisible();
  await expect(page.getByText(/^Download .+ now, or wait for Wi-Fi\?$/)).toBeVisible();
  await page.getByRole("button", { name: "Wait for Wi-Fi" }).click();
  await expect(page.getByText("Downloads wait for a connection that is not metered.").first()).toBeVisible();
  await page.getByRole("button", { name: "Download now" }).first().click();
  await expect(page.getByText("This connection is metered", { exact: true })).toHaveCount(0);
});

test("an import that looks like an existing transcript asks Merge or Keep both", async ({ page }) => {
  await open(page, { seed: { ms_mock_near_duplicate: "1" } });
  await nav(page, "Add transcripts");
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
  await page.evaluate(() => window.localStorage.setItem("ms_mock_near_duplicate", "1"));
  await page.getByRole("textbox", { name: "Paste a transcript" }).fill("[00:00] Speaker 1: The same words again.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  await expect(page.getByText("Looks like the same transcript").first()).toBeVisible();
  await page.getByRole("button", { name: "Keep both" }).click();
  await expect(page.getByText("Both transcripts stay.").first()).toBeVisible();
});

test("Help: crash files go into the diagnostics file only after the box is ticked", async ({ page }) => {
  await open(page);
  await nav(page, "Help");
  const box = page.getByRole("checkbox", { name: "Include crash files" });
  await expect(box).not.toBeChecked();
  await expect(page.getByText("A crash file may contain text from your transcripts. It stays on this PC unless you copy it.")).toBeVisible();
  await box.check();
  await expect(box).toBeChecked();
});

// Wave-3 review fixes (UX3-01 to UX3-15).

test("a blocked version with no fixed version downloaded offers Check now, not Install now", async ({ page }) => {
  await open(page, { seed: { ms_mock_update: "blocked_check" } });
  await expect(page.getByText("This version has a known problem. Update now.")).toBeVisible();
  await expect(page.getByText("Your libraries are safe. Choose Check now to get the fixed version.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Install now" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Check now" }).first()).toBeVisible();
});

test("a metered connection: the footer and Home ask for the OK, and Wait for Wi-Fi is remembered", async ({ page }) => {
  await open(page, { seed: { ms_mock_metered: "1" } });
  await expect(page.getByText("Downloads wait for your OK on this metered connection").first()).toBeVisible();
  await expect(page.getByText("Downloads wait for internet")).toHaveCount(0);
  await expect(page.getByText("This connection is metered", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Wait for Wi-Fi" }).click();
  await nav(page, "Components");
  await expect(page.getByText("Downloads wait for a connection that is not metered.").first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Wait for Wi-Fi" })).toHaveCount(0);
});

test("Ctrl+V of a near-duplicate asks Merge or Keep both in the import summary", async ({ page }) => {
  await open(page);
  await nav(page, "Add transcripts");
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
  await nav(page, "Home");
  await page.evaluate(() => {
    window.localStorage.setItem("ms_mock_near_duplicate", "1");
    const data = new DataTransfer();
    data.setData("text/plain", "[00:00] Speaker 1: The same words again.\n[00:05] Speaker 1: And once more.");
    window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data }));
  });
  await page.getByRole("dialog").getByRole("button", { name: "Add pasted text" }).click();
  const summary = page.getByRole("dialog", { name: "Import finished" });
  await expect(summary.getByText("Looks like the same transcript").first()).toBeVisible();
  await expect(summary.getByText(/Looks like “Sample interview/).first()).toBeVisible();
  await summary.getByRole("button", { name: "Merge" }).click();
  await expect(summary.getByText(/^Merged into “Sample interview/).first()).toBeVisible();
  await expect(summary.getByRole("button", { name: "Merge" })).toHaveCount(0);
  // Focus went to the result line, not to the page.
  expect(await page.evaluate(() => document.activeElement?.tagName !== "BODY")).toBe(true);
  await summary.getByRole("button", { name: "Done" }).click();
  await nav(page, "Add transcripts");
  await expect(page.getByRole("button", { name: "Merge" })).toHaveCount(0);
});

test("a Repair outcome shows next to its action at 1093×560", async ({ page }) => {
  await page.setViewportSize({ width: 1093, height: 560 });
  await open(page);
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Help and repair", exact: true }).click();
  await page.getByRole("button", { name: "Open Repair" }).first().click();
  const run = page.getByRole("button", { name: "Run: Reinstall previous version" });
  await run.scrollIntoViewIfNeeded();
  await run.click();
  const outcome = page.locator("[data-repair-outcome]").filter({ hasText: "No earlier installer was kept on this PC, so the releases page opened in your browser." });
  await expect(outcome).toBeVisible();
  await expect(outcome).toBeInViewport();
});

test("two start notices fold into one banner that opens to show both", async ({ page }) => {
  await page.setViewportSize({ width: 1093, height: 560 });
  await open(page, { seed: { ms_mock_webview2: "110.0.1587.41", ms_mock_notice: "catalog_restored" } });
  await expect(page.getByText("2 things need attention")).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 }).first()).toBeInViewport();
  await page.locator("button[aria-expanded='false']").first().click();
  await expect(page.getByText(/WebView2 Runtime 125 or newer/)).toBeVisible();
  await expect(page.getByText(/restored from the backup of 20 December 2026/)).toBeVisible();
});
