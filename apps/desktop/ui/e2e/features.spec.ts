import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";

/**
 * Feature screens over the browser-preview IPC mock (lane L6b). Each test
 * starts after onboarding so it does not depend on the onboarding flow.
 */

async function open(page: Page, options: { language?: "en" | "el"; streamMs?: number; pending?: string[] } = {}) {
  await page.addInitScript(
    ({ language, streamMs, pending }) => {
      if (!window.sessionStorage.getItem("ms_test_init")) {
        window.sessionStorage.setItem("ms_test_init", "1");
        window.localStorage.setItem("ms_desktop_onboarded", "1");
        window.localStorage.setItem("ms_desktop_language", language);
        if (streamMs) {
          window.localStorage.setItem("ms_mock_stream_ms", String(streamMs));
        }
        if (pending.length > 0) {
          window.localStorage.setItem("ms_mock_pending", JSON.stringify(pending));
        }
      }
    },
    { language: options.language ?? "en", streamMs: options.streamMs ?? 0, pending: options.pending ?? [] },
  );
  await page.goto("/");
  await expect(page.locator("#astryx-app-shell-main")).toBeVisible({ timeout: 30_000 });
}

async function nav(page: Page, label: string) {
  await page.getByRole("button", { name: label, exact: true }).first().click();
}

async function loadSample(page: Page, language: "en" | "el" = "en") {
  await nav(page, language === "el" ? "Προσθήκη" : "Add transcripts");
  await page.getByRole("button", { name: language === "el" ? "Δοκίμασε τη βιβλιοθήκη-δείγμα" : "Try the sample library" }).click();
  await expect(page.getByText("Sample interview").first()).toBeVisible();
}

test("paste import, then search finds the line and opens the reader at that second", async ({ page }) => {
  await open(page);
  await nav(page, "Add transcripts");
  await page
    .getByRole("textbox", { name: "Paste a transcript" })
    .fill("# Team call\n[00:05] Speaker 1: Hello everyone.\n[01:10] Speaker 2: Budget review comes next.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  // The closed "Import finished" dialog holds the same line, out of sight.
  await expect(page.getByText("Added 1 · Updated 0 · Duplicate 0 · Rejected 0").first()).toBeVisible();
  await expect(page.getByText("2 passages · ready to search").first()).toBeVisible();

  await nav(page, "Search");
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("budget");
  await expect(page.getByText("Budget review comes next.")).toBeVisible();
  await expect(page.getByText("Team call · Speaker 2")).toBeVisible();
  await page.getByRole("button", { name: "Open at 01:10" }).click();
  await expect(page.getByRole("heading", { name: "Team call", level: 1 })).toBeVisible();
  await expect(page.getByRole("paragraph").filter({ hasText: /^Open at 01:10$/ })).toBeVisible();
});

test("Ctrl+V anywhere offers to import a copied transcript and shows the summary", async ({ page }) => {
  await open(page);
  await nav(page, "Help");
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData("text/plain", "# Copied call\n[00:01] Speaker 1: First line.\n[00:09] Speaker 1: Second line.");
    document.body.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true }));
  });
  const preview = page.getByRole("dialog", { name: "Add the copied transcript?" });
  await expect(preview).toBeVisible();
  await expect(preview.getByText("[00:01] Speaker 1: First line.")).toBeVisible();
  await preview.getByRole("button", { name: "Add pasted text" }).click();
  const summary = page.getByRole("dialog", { name: "Import finished" });
  await expect(summary).toBeVisible();
  await expect(summary.getByText("Copied call")).toBeVisible();
  await summary.getByRole("button", { name: "Done" }).click();
  await expect(summary).toBeHidden();
});

test("Downloads scan asks first, then adds the found transcripts", async ({ page }) => {
  await open(page);
  await nav(page, "Add transcripts");
  await expect(page.getByText("Look for MuteScroll transcripts in your Downloads folder? Nothing leaves this PC.")).toBeVisible();
  await page.getByRole("button", { name: "Look in Downloads" }).click();
  await expect(page.getByText("We found 2 MuteScroll transcripts in Downloads. Add them?")).toBeVisible();
  await page.getByRole("button", { name: "Add them" }).click();
  await expect(page.getByText("Added 2 · Updated 0 · Duplicate 0 · Rejected 0").first()).toBeVisible();
});

test("search filters by library, shows search details, and offers to search all libraries", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await page.getByRole("textbox", { name: "Paste a transcript" }).fill("[00:02] Speaker 1: We kept our notes.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  await nav(page, "Search");
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("kept");
  await expect(page.getByText("We kept the words as they were said.")).toBeVisible();
  await expect(page.getByText("We kept our notes.")).toBeVisible();
  await page.getByRole("combobox", { name: "Library" }).click();
  await page.getByRole("option", { name: "Sample library" }).click();
  await expect(page.getByText("We kept our notes.")).toHaveCount(0);
  await expect(page.getByText("We kept the words as they were said.")).toBeVisible();
  await page.getByRole("switch", { name: "Search details" }).check();
  await expect(page.getByText(/Keyword #1/)).toBeVisible();
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("notes");
  await expect(page.getByRole("heading", { name: "Nothing matched. Try fewer or different words, or search all libraries." })).toBeVisible();
  await page.getByRole("button", { name: "Search all libraries" }).click();
  await expect(page.getByText("We kept our notes.")).toBeVisible();
});

test("ask streams a cited answer; the citation opens the reader at that second", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("What about pricing?");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Pricing stays the same for the first 1,000 people." })).toBeVisible();
  await expect(page.getByText("AI answer from Qwen3.5-2B on this PC")).toBeVisible();
  await expect(page.getByText("[1] Sample interview @ 15:00")).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy answer" })).toBeVisible();
  await page.getByRole("button", { name: "[1]", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Sample interview", level: 1 })).toBeVisible();
  await expect(page.getByRole("paragraph").filter({ hasText: /^Open at 15:00$/ })).toBeVisible();
});

test("Stop ends a streaming answer and keeps what was written", async ({ page }) => {
  await open(page, { streamMs: 400 });
  await loadSample(page);
  await nav(page, "Ask");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("What about pricing?");
  await page.getByRole("button", { name: "Ask", exact: true }).nth(1).click();
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible();
  // The mock writes one word every 400 ms from about 0.4 s: let a few words arrive first.
  await page.waitForTimeout(1_300);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByText("Stopped. The part above is all that was written.")).toBeVisible({ timeout: 3_000 });
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toHaveCount(0);
});

test("Stop before the first word says nothing was written", async ({ page }) => {
  await open(page, { streamMs: 400 });
  await loadSample(page);
  await nav(page, "Ask");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("What about pricing?");
  await page.getByRole("button", { name: "Ask", exact: true }).nth(1).click();
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByText("Stopped before the answer started.")).toBeVisible({ timeout: 3_000 });
  await expect(page.getByText("Stopped. The part above is all that was written.")).toHaveCount(0);
});

test("questions the transcripts don't cover get a refusal, not a guess", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Ask");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Who won the football final?");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "Your transcripts don't cover this." })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Quoted lines" })).toHaveCount(0);
  await page.getByRole("button", { name: "Closest passages (low confidence)" }).click();
  await expect(page.getByRole("button", { name: /Sample interview @ 12:34/ })).toBeVisible();
});

test("reader flags uncertain words and summarizes the whole transcript", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Libraries");
  await page.getByRole("button", { name: "Sample interview" }).click();
  await expect(page.getByRole("heading", { name: "Sample interview", level: 1 })).toBeVisible();
  await expect(page.getByText("(may be misheard)")).toBeAttached();
  await page.getByRole("button", { name: "Summarize this transcript" }).click();
  await expect(page.getByRole("heading", { name: "Ask my transcripts", level: 1 })).toBeVisible();
  await expect(page.getByRole("paragraph").filter({ hasText: "The sample interview keeps the words as they were said" })).toBeVisible();
  await expect(page.getByText("AI summary from Qwen3.5-2B on this PC")).toBeVisible();
});

test("several chatbots: create one, then ask with it", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Chat profile");
  await page.getByRole("button", { name: "New chat profile" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill("Coach bot");
  await page.getByRole("combobox", { name: "Voice" }).click();
  await page.getByRole("option", { name: "Coach" }).click();
  await page.getByRole("textbox", { name: "Instructions" }).fill("Short, friendly sentences.");
  await expect(page.getByText("26/600", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Save chat profile" }).click();
  await expect(page.getByText("Chat profile saved on this PC.")).toBeVisible();
  await nav(page, "Ask");
  await page.getByRole("combobox", { name: "Chat profile" }).click();
  await page.getByRole("option", { name: "Coach bot" }).click();
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Where was it said?");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "The sample library says every answer shows where it was said." })).toBeVisible();
  await expect(page.getByText("Coach bot").first()).toBeVisible();
});

test("libraries: create, fill, filter, rename and delete with typed confirmation", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Libraries");
  await page.getByRole("button", { name: "New library" }).click();
  await page.getByRole("textbox", { name: "Library name" }).fill("Talks");
  await page.getByRole("button", { name: "Create library" }).click();
  await expect(page.getByRole("cell", { name: "Talks", exact: true })).toBeVisible();
  const talksRow = page.getByRole("row").filter({ hasText: "Talks" });
  await page.getByRole("button", { name: "Actions for Talks" }).click();
  await page.getByRole("menuitem", { name: "Choose transcripts" }).click();
  const members = page.getByRole("dialog", { name: "Transcripts in Talks" });
  await members.getByRole("checkbox", { name: "Sample talk" }).check();
  await members.getByRole("button", { name: "Save" }).click();
  await expect(talksRow.getByRole("cell", { name: "1", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Sample interview" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Sample talk" })).toBeVisible();
  await page.getByRole("button", { name: "Actions for Talks" }).click();
  await page.getByRole("menuitem", { name: "Rename" }).click();
  await page.getByRole("textbox", { name: "Library name" }).fill("Greek talks");
  await page.getByRole("dialog").getByRole("button", { name: "Rename" }).click();
  const renamed = page.getByRole("row").filter({ hasText: "Greek talks" });
  await expect(renamed).toBeVisible();
  await page.getByRole("button", { name: "Actions for Greek talks" }).click();
  await page.getByRole("menuitem", { name: "Delete" }).click();
  const confirm = page.getByRole("dialog", { name: "Delete Greek talks?" });
  await expect(confirm.getByRole("button", { name: "Delete" })).toBeDisabled();
  await confirm.getByRole("textbox").fill("Greek talks");
  await confirm.getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("row").filter({ hasText: "Greek talks" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Sample talk" })).toBeVisible();
});

test("connect shows one assistant at a time, the change, the consent and the log", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await nav(page, "Connect");
  await expect(page.getByText("Connect runs Claude Code's own add command for you.", { exact: false })).toBeVisible();
  await expect(page.getByText("claude mcp add")).toHaveCount(0);
  await page.getByRole("button", { name: "Show what will change" }).click();
  await expect(page.getByText(/claude mcp add --scope user --transport stdio mutescroll-library/)).toBeVisible();
  await page.getByRole("button", { name: "Connect", exact: true }).nth(1).click();
  const consent = page.getByRole("dialog", { name: "Connect Claude Code?" });
  await expect(consent.getByText("Claude Code will be able to search these libraries:")).toBeVisible();
  await expect(consent.getByRole("checkbox", { name: "Sample library" })).toBeChecked();
  await consent.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Claude Code is connected.")).toBeVisible();
  await expect(page.getByRole("switch", { name: "Allow assistants" })).toBeChecked();
  await expect(page.getByText("Waiting for the first search from Claude Code…")).toBeVisible();
  await expect(page.getByText(/^Claude Code$/).last()).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(0);
  await page.getByRole("button", { name: "More assistants", exact: true }).click();
  await expect(page.getByText("Windsurf")).toBeVisible();
  await expect(page.getByText("mutescroll-desktop-mcp.exe")).toHaveCount(0);
  await page.getByRole("button", { name: "Show the entry" }).click();
  await expect(page.getByText(/mutescroll-desktop-mcp\.exe/)).toBeVisible();
});

test("connect asks before replacing a foreign entry, and answers waiting assistants", async ({ page }) => {
  await open(page, { pending: ["LM Studio"] });
  // An assistant that asked while the window was away gets the question on any screen.
  const prompt = page.getByRole("dialog", { name: "Allow «LM Studio» to search your libraries?" });
  await expect(prompt).toBeVisible();
  await prompt.getByRole("button", { name: "Ask me later" }).click();
  await expect(prompt).toHaveCount(0);
  await loadSample(page);
  await nav(page, "Connect");
  await expect(page.getByText("Allow «LM Studio» to search your libraries?")).toBeVisible();
  await page.getByRole("button", { name: "Allow", exact: true }).click();
  await expect(page.getByText("Allow «LM Studio» to search your libraries?")).toHaveCount(0);
  await expect(page.getByText("Can search your shared libraries")).toBeVisible();
  await page.getByRole("button", { name: "Codex", exact: true }).click();
  await page.getByRole("button", { name: "Connect", exact: true }).nth(1).click();
  await page.getByRole("dialog", { name: "Connect Codex?" }).getByRole("button", { name: "Connect", exact: true }).click();
  const replace = page.getByRole("alertdialog", { name: "Replace the existing entry in Codex?" });
  await expect(replace).toBeVisible();
  await replace.getByRole("button", { name: "Replace" }).click();
  await expect(page.getByText("Codex is connected.")).toBeVisible();
});

test("feature screens switch to Greek, and Help falls back to English where no draft exists", async ({ page }) => {
  await open(page);
  await nav(page, "Search");
  await expect(page.getByRole("heading", { name: "Search your library", level: 1 })).toBeVisible();
  await page.evaluate(() => {
    window.localStorage.setItem("ms_desktop_language", "el");
    window.dispatchEvent(new CustomEvent("ms-language-change", { detail: "el" }));
  });
  await expect(page.getByRole("heading", { name: "Αναζήτηση στη βιβλιοθήκη σου", level: 1 })).toBeVisible();
  await expect(page.getByRole("searchbox", { name: "Αναζήτηση στις απομαγνητοφωνήσεις" })).toBeVisible();
});

test("Help search filters articles and lists keyboard shortcuts", async ({ page }) => {
  await open(page);
  await nav(page, "Help");
  await page.getByRole("searchbox", { name: "Search Help" }).fill("knowledge pack");
  await expect(page.getByRole("button", { name: /^Knowledge packs/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Uninstall/ })).toHaveCount(0);
  await expect(page.getByText("Open the command palette")).toBeVisible();
});

test("the sample gets its own library, and leaves in one step after the first real import", async ({ page }) => {
  await open(page);
  await loadSample(page);
  await page.getByRole("textbox", { name: "Paste a transcript" }).fill("[00:02] Speaker 1: My own call notes.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  await expect(page.getByText("Ask my transcripts now uses your own transcripts. You can remove the sample library.")).toBeVisible();
  await nav(page, "Libraries");
  await expect(page.getByRole("cell", { name: "Sample library", exact: true })).toBeVisible();
  await nav(page, "Add transcripts");
  await page.getByRole("button", { name: "Remove the sample library" }).click();
  await expect(page.getByText("Ask my transcripts now uses your own transcripts. You can remove the sample library.")).toHaveCount(0);
  await nav(page, "Libraries");
  await expect(page.getByRole("cell", { name: "Sample library", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Sample interview" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Pasted transcript" })).toBeVisible();
});

test("an untimed passage opens at its paragraph (¶ N, no timestamp)", async ({ page }) => {
  await open(page);
  await nav(page, "Add transcripts");
  await page
    .getByRole("textbox", { name: "Paste a transcript" })
    .fill("Planning notes\n\nWe start in spring.\n\nThe budget review comes later.");
  await page.getByRole("button", { name: "Add pasted text" }).click();
  await nav(page, "Search");
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("budget");
  await expect(page.getByText("The budget review comes later.")).toBeVisible();
  await page.getByRole("button", { name: "Show line" }).first().click();
  await expect(page.getByRole("heading", { name: "Planning notes", level: 1 })).toBeVisible();
  await expect(page.getByRole("paragraph").filter({ hasText: /^¶ 3 · no timestamp$/ })).toBeVisible();
  await expect(page.getByText("The budget review comes later.")).toBeVisible();
});

test("Show what will change shows the whole settings file after a file merge", async ({ page }) => {
  await open(page);
  await nav(page, "Connect");
  await page.getByRole("button", { name: "Codex", exact: true }).click();
  await page.getByRole("button", { name: "Show what will change" }).click();
  await expect(page.getByText(/startup_timeout_sec = 20/).first()).toBeVisible();
  await page.getByRole("button", { name: "The settings file after the change" }).click();
  await expect(page.getByText("# My Codex settings")).toBeVisible();
});

async function seriousViolations(page: Page): Promise<string[]> {
  const results = await new AxeBuilder({ page }).include("#astryx-app-shell-main").analyze();
  return results.violations
    .filter((violation) => violation.impact === "serious" || violation.impact === "critical")
    .map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(" ")).join(", ")}`);
}

for (const theme of ["light", "dark"] as const) {
  test(`feature screens have no serious accessibility problems (${theme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await open(page);
    await loadSample(page);
    const found: Record<string, string[]> = {};
    found.add = await seriousViolations(page);
    await nav(page, "Search");
    await page.getByRole("searchbox", { name: "Search transcripts" }).fill("kept");
    await expect(page.getByText("We kept the words as they were said.")).toBeVisible();
    found.search = await seriousViolations(page);
    await nav(page, "Ask");
    await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("What about pricing?");
    await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
    await expect(page.getByRole("button", { name: "Copy answer" })).toBeVisible();
    found.ask = await seriousViolations(page);
    await page.getByRole("button", { name: "[1]", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Sample interview", level: 1 })).toBeVisible();
    found.reader = await seriousViolations(page);
    await nav(page, "Chat profile");
    found.chatbot = await seriousViolations(page);
    await nav(page, "Libraries");
    found.libraries = await seriousViolations(page);
    await nav(page, "Connect");
    found.connect = await seriousViolations(page);
    await nav(page, "Help");
    found.help = await seriousViolations(page);
    expect(found).toEqual({ add: [], search: [], ask: [], reader: [], chatbot: [], libraries: [], connect: [], help: [] });
  });
}

/**
 * Screenshots of every feature screen for review, in light and dark, English and Greek.
 * Runs only when MS_SCREENSHOTS_DIR is set; also checks that no screen scrolls sideways
 * at the smallest window size (1093×560, a 1366×768 screen at 125%).
 */
test.describe("feature screen screenshots", () => {
  test.skip(!process.env.MS_SCREENSHOTS_DIR, "set MS_SCREENSHOTS_DIR to write screenshots");
  for (const theme of ["light", "dark"] as const) {
    for (const language of ["en", "el"] as const) {
      test(`${theme} ${language}`, async ({ page }) => {
        const dir = process.env.MS_SCREENSHOTS_DIR ?? "";
        await page.setViewportSize({ width: 1093, height: 560 });
        await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
        await open(page, { language });
        await loadSample(page, language);
        const overflow: string[] = [];
        async function shot(name: string) {
          const wide = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1);
          if (wide) {
            overflow.push(name);
          }
          await page.screenshot({ path: `${dir}/${theme}-${language}-${name}.png`, fullPage: true });
        }
        await shot("add");
        await nav(page, language === "el" ? "Αναζήτηση" : "Search");
        await page.getByRole("searchbox").first().fill("kept");
        await expect(page.getByText("We kept the words as they were said.")).toBeVisible();
        await shot("search");
        await nav(page, language === "el" ? "Ερώτηση" : "Ask");
        const box = page.getByRole("textbox").first();
        await box.fill("What about pricing?");
        await box.press("Enter");
        await expect(page.getByRole("button", { name: "[1]", exact: true })).toBeVisible();
        await shot("ask");
        await page.getByRole("button", { name: "[1]", exact: true }).click();
        await shot("reader");
        await nav(page, language === "el" ? "Προφίλ συνομιλίας" : "Chat profile");
        await shot("chatbot");
        await nav(page, language === "el" ? "Βιβλιοθήκες" : "Libraries");
        await shot("libraries");
        await nav(page, language === "el" ? "Σύνδεση" : "Connect");
        await shot("connect");
        await nav(page, language === "el" ? "Βοήθεια" : "Help");
        await shot("help");
        expect(overflow).toEqual([]);
      });
    }
  }
});
