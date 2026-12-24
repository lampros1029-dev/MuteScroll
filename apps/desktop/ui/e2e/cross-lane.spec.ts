import { expect, test, type Page } from "@playwright/test";

/**
 * Integration group G3 (24 Dec): the UI side of the requests from lanes L3, L4, L5, L6a and
 * L6b, over the browser-preview IPC mock. The mock follows the Rust payloads
 * (`src/ipc/contract.test.ts` checks its fields against the Rust structs).
 */

type OpenOptions = { onboarded?: boolean; seed?: Record<string, string> };

async function open(page: Page, options: OpenOptions = {}) {
  await page.addInitScript(
    ({ onboarded, seed }) => {
      if (window.sessionStorage.getItem("ms_g3_init")) {
        return;
      }
      window.sessionStorage.setItem("ms_g3_init", "1");
      window.localStorage.clear();
      window.localStorage.setItem("ms_desktop_language", "en");
      if (onboarded) {
        window.localStorage.setItem("ms_desktop_onboarded", "1");
      }
      for (const [key, value] of Object.entries(seed)) {
        window.localStorage.setItem(key, value);
      }
    },
    { onboarded: options.onboarded ?? true, seed: options.seed ?? {} },
  );
  await page.goto("/");
  await expect(page.locator("#root *").first()).toBeVisible({ timeout: 60_000 });
}

async function nav(page: Page, label: string) {
  await page.getByRole("button", { name: label, exact: true }).first().click();
}

async function loadSample(page: Page) {
  await nav(page, "Add transcripts");
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
}

/** Emits an event on the preview's mock bus, as the Rust core would. */
async function emitEvent(page: Page, name: string, payload: unknown) {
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

test("ask: a follow-up stays in its conversation, a long answer says it may be cut short", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  const box = page.getByRole("textbox", { name: "Ask about your transcripts" });
  await box.fill("What about pricing?");
  await box.press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Pricing stays the same for the first 1,000 people." })).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy answer" })).toBeVisible();

  // The follow-up sends the conversation_id from chat://done, so it joins the same chat.
  await box.fill("Tell me everything that was said about pricing");
  await box.press("Enter");
  await expect(page.getByText("This answer reached the length limit on this PC and may be cut short.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy answer" })).toHaveCount(2);

  await page.getByRole("button", { name: "New chat" }).click();
  await expect(page.getByText("Tell me everything that was said about pricing")).toHaveCount(0);
  // One conversation in the history, under its first question.
  await expect(page.getByText("What about pricing?")).toHaveCount(1);
  await page.getByText("What about pricing?").click();
  await expect(page.getByText("Tell me everything that was said about pricing")).toBeVisible();
  await expect(page.getByText("This answer reached the length limit on this PC and may be cut short.")).toBeVisible();

  // An answer in the other language says so under the bubble.
  await page.getByRole("button", { name: "New chat" }).click();
  await box.fill("Τι λέει για τις τιμές;");
  await box.press("Enter");
  await expect(page.getByText("Answer in Greek")).toBeVisible();
});

test("connect: a broken entry shows Needs repair, and Connect fixes it", async ({ page }) => {
  await open(page, { seed: { ms_mock_needs_repair: JSON.stringify(["cursor"]) } });
  await loadSample(page);
  await nav(page, "Connect");
  await page.getByRole("button", { name: "Cursor", exact: true }).click();
  await expect(page.getByText("Needs repair").first()).toBeVisible();
  await expect(
    page.getByText("Cursor still lists MuteScroll Desktop, but the helper it starts is no longer on this PC. Connect again to fix it."),
  ).toBeVisible();
  // The banner's own Connect button is the fix (after the sidebar's Connect, before step 1).
  const connects = page.getByRole("button", { name: "Connect", exact: true });
  await expect(connects).toHaveCount(3);
  await connects.nth(1).click();
  await page.getByRole("dialog", { name: "Connect Cursor?" }).getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Cursor is connected.")).toBeVisible();
  await expect(page.getByText("Needs repair")).toHaveCount(0);
});

test("an assistant asking to search gets the question on any screen", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Home");
  // The core adds the client to its waiting list, then emits assistants://pending with its name.
  await page.evaluate(() => window.localStorage.setItem("ms_mock_pending", JSON.stringify(["Zed"])));
  await emitEvent(page, "assistants://pending", "Zed");
  const prompt = page.getByRole("dialog", { name: "Allow «Zed» to search your libraries?" });
  await expect(prompt).toBeVisible();
  await expect(prompt.getByText("«Zed» asked MuteScroll Desktop to search your libraries.", { exact: false })).toBeVisible();
  await prompt.getByRole("button", { name: "Don't allow" }).click();
  await expect(prompt).toHaveCount(0);
  await nav(page, "Connect");
  await expect(page.getByText("Zed", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("Can't search your libraries").first()).toBeVisible();
  await expect(page.getByText("Allow «Zed» to search your libraries?")).toHaveCount(0);
});

test("safe mode: the banner shows on Home and Settings and opens Repair", async ({ page }) => {
  await open(page, { seed: { ms_mock_safe_mode: "1" } });
  const banner = "MuteScroll Desktop started in safe mode after a problem. Your libraries are safe.";
  // The splash opens Repair first, which has its own safe-mode banner.
  await expect(page.getByRole("heading", { name: "Repair", level: 1 })).toBeVisible();
  await nav(page, "Home");
  await expect(page.getByText(banner)).toBeVisible();
  await page.getByRole("button", { name: "Open Repair" }).click();
  await expect(page.getByRole("heading", { name: "Repair", level: 1 })).toBeVisible();
  await nav(page, "Settings");
  await expect(page.getByRole("heading", { name: "Settings", level: 1 })).toBeVisible();
  await expect(page.getByText(banner)).toBeVisible();
});

test("settings: the download speed limit and offline mode stay after a restart", async ({ page }) => {
  await open(page);
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Network", exact: true }).click();
  const limit = page.getByRole("combobox", { name: "Download speed limit" });
  await expect(limit).toContainText("No limit");
  await limit.click();
  await page.getByRole("option", { name: "2 MB/s" }).click();
  await expect(page.getByText("Saved on this PC.")).toBeVisible();
  const offline = page.getByRole("switch", { name: "Offline mode" });
  await offline.check();
  await expect(offline).toBeChecked();
  await page.reload();
  await nav(page, "Settings");
  await page.getByRole("button", { name: "Network", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "Download speed limit" })).toContainText("2 MB/s");
  await expect(page.getByRole("switch", { name: "Offline mode" })).toBeChecked();
});

test("onboarding: a finished onboarding survives a reset WebView profile", async ({ page }) => {
  await open(page, { onboarded: false });
  await expect(page.getByRole("heading", { name: "Welcome", level: 2 })).toBeVisible();
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await page.getByRole("button", { name: "Skip for now" }).click();
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
  // WebView2 storage gone; the core's settings (settings_set onboarded) still say it is done.
  await page.evaluate(() => {
    window.localStorage.removeItem("ms_desktop_onboarded");
    window.localStorage.removeItem("ms_desktop_onboarding_step");
  });
  await page.reload();
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Welcome", level: 2 })).toHaveCount(0);
});

test("onboarding: the core's step resumes onboarding when the WebView profile lost it", async ({ page }) => {
  await open(page, { onboarded: false });
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
  await page.evaluate(() => window.localStorage.removeItem("ms_desktop_onboarding_step"));
  await page.reload();
  await expect(page.getByRole("heading", { name: "Add transcripts", level: 2 })).toBeVisible();
});

test("libraries: search and chat with one library, and restore says what came back", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Libraries");
  await page.getByRole("button", { name: "Actions for Sample library" }).click();
  await page.getByRole("menuitem", { name: "Search this library" }).click();
  await expect(page.getByRole("searchbox", { name: "Search transcripts" })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Library" })).toContainText("Sample library");

  await nav(page, "Libraries");
  await page.getByRole("combobox", { name: "Show" }).click();
  await page.getByRole("option", { name: "Sample library" }).click();
  await page.getByRole("button", { name: "Chat with this library" }).click();
  await expect(page.getByRole("heading", { name: "Ask my transcripts", level: 1 })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Answer from" })).toContainText("Sample library");

  // The sidebar opens Search on every library again.
  await nav(page, "Search");
  await expect(page.getByRole("combobox", { name: "Library" })).toContainText("All libraries");

  await nav(page, "Libraries");
  await page.getByRole("button", { name: "Restore from backup" }).click();
  await expect(page.getByText("Backup restored on this PC.")).toBeVisible();
  await expect(page.getByText("1 library brought back.")).toBeVisible();
  await expect(page.getByText("2 transcripts brought back.")).toBeVisible();
});
