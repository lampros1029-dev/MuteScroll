import { expect, test, type Page } from "@playwright/test";

async function finishOnboarding(page: Page) {
  await expect(page.getByRole("heading", { name: "MuteScroll Desktop" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Continue" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Skip for now" })).toHaveCount(0);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Start" }).click();
  await page.getByRole("button", { name: "Skip for now" }).click();
  await expect(page.getByRole("heading", { name: "Your transcripts, on this PC" })).toBeVisible();
}

test("onboarding requires a language, then opens Home", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await expect(page.getByText("Your transcripts stay on this PC unless you connect an assistant.")).toBeVisible();
});

test("sample library, search, and transcript reader", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await expect(page.getByText("Sample interview")).toBeVisible();
  await page.getByRole("button", { name: "Search" }).first().click();
  await page.getByRole("searchbox", { name: "Search transcripts" }).fill("kept");
  await expect(page.getByText("We kept the words as they were said.")).toBeVisible();
  await expect(page.getByText("Open at 12:34")).toBeVisible();
  await page.getByRole("button", { name: "Libraries" }).click();
  await page.getByRole("button", { name: "Sample interview" }).click();
  await expect(page.getByRole("heading", { name: "Sample interview" })).toBeVisible();
  await expect(page.getByText("12:34").first()).toBeVisible();
  await page.getByRole("button", { name: "Ask about this transcript" }).click();
  await expect(page.getByRole("heading", { name: "Ask my transcripts" })).toBeVisible();
});

test("ask, connect, and local diagnostics stay on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await page.getByRole("button", { name: "Ask" }).first().click();
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Where was it said?");
  await page.getByRole("button", { name: "Ask" }).nth(1).click();
  await expect(page.getByRole("paragraph").filter({ hasText: "The sample library says every answer shows where it was said." })).toBeVisible();
  await expect(page.getByText("Quoted lines")).toBeVisible();
  await expect(page.getByText("Open at 18:02").first()).toBeVisible();
  await page.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("heading", { name: "Connect an assistant" })).toBeVisible();
  await expect(page.getByText("mcp.json")).toHaveCount(0);
  await expect(page.getByText("{")).toHaveCount(0);
  await page.getByRole("button", { name: "Help" }).click();
  await page.getByText("Your first chatbot").click();
  await expect(page.getByText("Ask my transcripts is created for you.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page.getByRole("button", { name: "Create diagnostics file" }).click();
  await expect(page.getByText("Diagnostics stay on this PC.", { exact: true })).toBeVisible();
});

test("chat profile and command palette stay on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Chat profile" }).click();
  await expect(page.getByRole("heading", { name: "Chat profile" })).toBeVisible();
  await page.getByRole("button", { name: "Save chat profile" }).click();
  await expect(page.getByText("Chat profile saved on this PC.")).toBeVisible();
  await page.keyboard.press("Control+K");
  await expect(page.getByRole("dialog", { name: "Command palette" })).toBeVisible();
  await page.getByRole("option", { name: "Search" }).click();
  await expect(page.getByRole("heading", { name: "Search your library" })).toBeVisible();
});

test("components download progress stays on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Components" }).click();
  await expect(page.getByRole("heading", { name: "Components" })).toBeVisible();
  await expect(page.getByText("Search works now. Answer models download to this PC.")).toBeVisible();
  await page.getByRole("button", { name: "Download" }).first().click();
  await expect(page.getByText("Your chatbot is getting ready. You can search now.")).toBeVisible();
  await expect(page.getByText("Download progress").first()).toBeVisible();
});

test("help articles and chat history persist on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Help" }).click();
  await page.getByText("MuteScroll Desktop asks questions about the transcripts on this PC.").click();
  await expect(page.getByText("Search works as soon as transcripts are added.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page.getByText("Drop TXT, Markdown, SRT, VTT, JSON or DOCX files onto Add transcripts, or choose files from this PC.").click();
  await expect(page.getByText("Each file becomes searchable on this PC.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page.getByText("Ask my transcripts is created for you.").click();
  await expect(page.getByText("Instructions are style only and stay under 600 characters.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page
    .getByRole("button", {
      name: "Timestamps Search uses the same timestamps. Open at 12:34 takes you to the line that was said then.",
      exact: true,
    })
    .click();
  await expect(page.getByText("When a file has timestamps, the citation uses that second")).toBeVisible();
  await expect(page.getByText("Search uses the same timestamps.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page.getByText("Transcripts, chats, chat profiles, and diagnostics stay on this PC. Nothing uploads from this app on its own.").click();
  await expect(page.getByText("Search and Ask run on this PC.")).toBeVisible();
  await page.getByRole("button", { name: "Back to Help" }).click();
  await page.getByText("Uninstall MuteScroll Desktop from Windows Settings. The installer is per user and does not need administrator rights.").click();
  await expect(page.getByText("Uninstall removes the program, shortcuts, and only the assistant entries this app added.")).toBeVisible();
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await page.getByRole("button", { name: "Ask" }).first().click();
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Where was it said?");
  await page.getByRole("button", { name: "Ask" }).nth(1).click();
  await expect(page.getByText("Recent questions")).toBeVisible();
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByRole("button", { name: "Ask" }).first().click();
  await expect(page.getByText("Recent questions")).toBeVisible();
  await expect(page.getByText("Where was it said?").first()).toBeVisible();
});

test("ask history, backup, and connection check stay on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Try the sample library" }).click();
  await page.getByRole("button", { name: "Ask" }).first().click();
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).fill("Where was it said?");
  await page.getByRole("textbox", { name: "Ask about your transcripts" }).press("Enter");
  await expect(page.getByRole("paragraph").filter({ hasText: "The sample library says every answer shows where it was said." })).toBeVisible();
  await expect(page.getByText("Recent questions")).toBeVisible();
  await page.getByRole("button", { name: "Libraries" }).click();
  await page.getByRole("button", { name: "Back up my libraries" }).click();
  await expect(page.getByText("Backup is ready on this PC.")).toBeVisible();
  await page.getByRole("button", { name: "Connect" }).click();
  await page.getByRole("button", { name: "Check this connection" }).click();
  await expect(page.getByText("Connection helpers passed on this PC.")).toBeVisible();
});

test("chat profiles can add a second profile on this PC", async ({ page }) => {
  await page.goto("/");
  await finishOnboarding(page);
  await page.getByRole("button", { name: "Chat profile" }).click();
  await page.getByRole("button", { name: "New chat profile" }).click();
  await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue("New chat profile");
  await page.getByRole("button", { name: "Save chat profile" }).click();
  await expect(page.getByText("Chat profile saved on this PC.")).toBeVisible();
});
