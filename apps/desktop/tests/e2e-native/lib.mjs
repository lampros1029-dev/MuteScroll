// Shared helpers for driving the real MuteScroll Desktop window over CDP (WebView2).
// No absolute paths: Playwright comes from apps/desktop/ui/node_modules, output goes to
// MSD_E2E_OUT (default tests/e2e-native/out, gitignored) and the debugging port is
// MSD_E2E_CDP_PORT (default 9333). The app must have been started with
// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port> (app.mjs does that).
import { appendFileSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const E2E_DIR = here;
export const DESKTOP = path.resolve(here, "../..");
const require = createRequire(path.join(DESKTOP, "ui", "package.json"));
const { chromium } = require("@playwright/test");

export const OUT = path.resolve(process.env.MSD_E2E_OUT || path.join(here, "out"));
export const SHOTS = path.join(OUT, "shots");
export const LOGS = path.join(OUT, "logs");
export const CDP_PORT = process.env.MSD_E2E_CDP_PORT || process.env.CDP_PORT || "9333";
mkdirSync(SHOTS, { recursive: true });
mkdirSync(LOGS, { recursive: true });

export const out = (k, v) => console.log(k, typeof v === "string" ? v : JSON.stringify(v));

/** Connects to the app's page. Collects console errors, page errors and CSP violations. */
export async function connect(port = CDP_PORT) {
  const browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const ctx = browser.contexts()[0];
  const page = ctx.pages().find((p) => p.url().startsWith("http://tauri.localhost")) || ctx.pages()[0];
  const errors = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(`[console.${m.type()}] ${m.text()}`);
  });
  page.on("pageerror", (e) => errors.push(`[pageerror] ${String(e)}`));
  // Log.enable replays the entries collected so far (CSP violations land here).
  const cdp = await ctx.newCDPSession(page);
  const logEntries = [];
  cdp.on("Log.entryAdded", ({ entry }) => {
    if (entry.level === "error" || entry.level === "warning") logEntries.push(`[log.${entry.level}/${entry.source}] ${entry.text} ${entry.url || ""}`);
  });
  await cdp.send("Log.enable");
  await installCspWatch(page);
  const session = {
    browser,
    page,
    errors,
    logEntries,
    async shot(name) {
      const file = path.join(SHOTS, `${name}.png`);
      await page.screenshot({ path: file });
      console.log("SHOT", file);
      return file;
    },
    async invoke(cmd, args) {
      return page.evaluate(
        async ([c, a]) => {
          try {
            return { ok: true, value: await window.__TAURI_INTERNALS__.invoke(c, a ?? {}) };
          } catch (e) {
            return { ok: false, error: typeof e === "string" ? e : (e && e.message) || JSON.stringify(e) };
          }
        },
        [cmd, args],
      );
    },
    async text() {
      return page.locator("body").innerText();
    },
    async csp() {
      return page.evaluate(() => window.__msdCsp || []).catch(() => []);
    },
    /** Console errors (warnings excluded) and CSP violations seen so far. */
    async problems() {
      const csp = await session.csp();
      const consoleErrors = errors.filter((e) => !e.startsWith("[console.warning]"));
      const logErrors = logEntries.filter((e) => e.startsWith("[log.error"));
      return { consoleErrors, logErrors, csp };
    },
    async finish(step) {
      await page.waitForTimeout(300);
      const csp = await session.csp();
      const report = { step, errors, logEntries, csp };
      appendFileSync(path.join(LOGS, "console.jsonl"), JSON.stringify({ at: new Date().toISOString(), ...report }) + "\n");
      console.log("CONSOLE_ERRORS", JSON.stringify(errors));
      console.log("LOG_ENTRIES", JSON.stringify(logEntries));
      console.log("CSP", JSON.stringify(csp));
      await browser.close().catch(() => undefined);
    },
  };
  return session;
}

/** Records securitypolicyviolation events in window.__msdCsp (again after each reload). */
export async function installCspWatch(page) {
  await page.evaluate(() => {
    if (!window.__msdCsp) {
      window.__msdCsp = [];
      document.addEventListener("securitypolicyviolation", (e) => {
        window.__msdCsp.push(`${e.violatedDirective} ${e.blockedURI} ${e.sample || ""}`);
      });
    }
  });
}

/** Clicks a navigation button by its accessible name. */
export async function nav(page, label) {
  await page.getByRole("button", { name: label, exact: true }).first().click();
  await page.waitForTimeout(700);
}

/** Records Tauri events in window.__ev ({ t, e, p }). */
export async function listen(page, events = ["chat://sources", "chat://status", "chat://progress", "chat://delta", "chat://done"]) {
  await page.evaluate(async (names) => {
    window.__ev = window.__ev || [];
    window.__evNames = window.__evNames || [];
    const I = window.__TAURI_INTERNALS__;
    for (const e of names) {
      if (window.__evNames.includes(e)) continue;
      window.__evNames.push(e);
      await I.invoke("plugin:event|listen", {
        event: e,
        target: { kind: "Any" },
        handler: I.transformCallback((ev) => window.__ev.push({ t: performance.now(), e, p: ev.payload })),
      });
    }
  }, events);
}

/** Types a question in Ask (or presses Summarize) and waits for chat://done. Returns its payload. */
export async function askInUi(page, question, { summary = false, timeoutMs = 240000 } = {}) {
  await listen(page);
  await page.evaluate(() => (window.__ev = []));
  const box = page.getByRole("textbox", { name: /Ask about|Ρώτα/ }).first();
  await box.fill(question);
  if (summary) await page.getByRole("button", { name: /Summarize|Σύνοψη|Περίληψη/ }).first().click();
  else await box.press("Enter");
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const done = await page.evaluate(() => window.__ev.find((x) => x.e === "chat://done"));
    if (done) {
      await page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first().waitFor({ state: "detached", timeout: 15000 }).catch(() => {});
      await page.waitForTimeout(800);
      return done.p;
    }
    await page.waitForTimeout(300);
  }
  return null;
}

/** Polls `chat_status` until the answer model is ready. */
export async function waitChatReady(session, seconds = 240) {
  for (let i = 0; i < seconds; i += 1) {
    const st = await session.invoke("chat_status");
    if (st.ok && st.value && st.value.ready) return st.value;
    await session.page.waitForTimeout(1000);
  }
  return null;
}
