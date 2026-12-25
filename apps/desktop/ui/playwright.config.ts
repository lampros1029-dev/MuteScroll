import { defineConfig, devices } from "@playwright/test";

/**
 * The dev server port follows MSD_UI_PORT (vite.config.ts reads the same variable), so two
 * agents can run e2e at once on their own ports. Default 5173.
 */
const port = Number(process.env.MSD_UI_PORT) || 5173;
const baseURL = `http://127.0.0.1:${port}`;

export default defineConfig({
  testDir: "./e2e",
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  retries: process.env.CI ? 1 : 0,
  // A cold Vite start on this PC takes more than 30 s: the warm-up loads the first page once,
  // with its own long timeout, before any test runs.
  globalSetup: "./e2e/warm-up.ts",
  use: {
    baseURL,
    trace: "on-first-retry",
    navigationTimeout: 90_000,
  },
  webServer: {
    command: "npm run dev",
    url: baseURL,
    env: { MSD_UI_PORT: String(port) },
    reuseExistingServer: !process.env.CI,
    timeout: 180_000,
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"], channel: "chrome" },
    },
  ],
});
