import { chromium, type FullConfig } from "@playwright/test";

/**
 * Loads the first page once before the tests run. A cold Vite start optimizes the
 * dependencies on the first request and then reloads the page, which on this PC takes more
 * than 30 s; after the warm-up every test starts against a warm server.
 */
export default async function warmUp(config: FullConfig) {
  const baseURL = config.projects[0]?.use.baseURL ?? config.webServer?.url;
  if (!baseURL) {
    return;
  }
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    const page = await browser.newPage();
    for (let attempt = 0; attempt < 3; attempt += 1) {
      try {
        await page.goto(baseURL, { waitUntil: "domcontentloaded", timeout: 120_000 });
        await page.locator("#root *").first().waitFor({ timeout: 120_000 });
        return;
      } catch (error) {
        if (attempt === 2) {
          throw error;
        }
      }
    }
  } finally {
    await browser.close();
  }
}
