#!/usr/bin/env node
// Prepares a run folder like run.mjs (copy of the app, fake profile, runtime layout), starts the
// app, finishes onboarding in English, imports the msd-ingest fixture exports, and leaves the app
// running for a caller such as tests/soak.ps1. Prints one line: READY {"pid", "work", "app",
// "cdpPort", "env"} (the env the caller must use for --quit-running and the bridge).
//
//   node tests/e2e-native/start-app.mjs --app <exe> --work <dir> [--runtime real|fake|none]
//        [--fake-server <exe> --launcher <exe>] [--cdp-port 9333]
import { copyFileSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";
import { processes, startApp } from "./app.mjs";
import { connect, DESKTOP } from "./lib.mjs";
import { makeProfile } from "./profile.mjs";
import { layoutRuntime } from "./runtime-layout.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const appExe = path.resolve(arg("app", ""));
const work = path.resolve(arg("work", ""));
const fakeServer = arg("fake-server") ? path.resolve(arg("fake-server")) : null;
const launcher = arg("launcher") ? path.resolve(arg("launcher")) : null;
const mode = arg("runtime", process.env.MSD_E2E_REAL === "1" ? "real" : fakeServer ? "fake" : "none");
const cdpPort = arg("cdp-port", "9333");
if (!existsSync(appExe) || !arg("work")) throw new Error("usage: start-app.mjs --app <exe> --work <dir> [--runtime real|fake|none]");
if (processes(["MuteScrollDesktop.exe"]).length) throw new Error("another MuteScroll Desktop is running (single instance per user)");

rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 });
const appDir = path.join(work, "app");
mkdirSync(appDir, { recursive: true });
const app = path.join(appDir, path.basename(appExe));
copyFileSync(appExe, app);
const bridge = path.join(path.dirname(appExe), "mutescroll-desktop-mcp.exe");
if (existsSync(bridge)) copyFileSync(bridge, path.join(appDir, "mutescroll-desktop-mcp.exe"));
const env = makeProfile(work, { cdpPort });
const layout = layoutRuntime({ mode, appDir, dataRoot: env.MSD_DATA_ROOT, fakeServer, launcher });
const child = await startApp({ exe: app, env, cdpPort, tag: `start-${mode}`, detached: true });
child.unref();

let s = null;
for (let attempt = 0; attempt < 6; attempt += 1) {
  s = await connect(cdpPort);
  let ok = false;
  for (let i = 0; i < 15 && !ok; i += 1) {
    ok = await s.page.evaluate(() => typeof window.__TAURI_INTERNALS__ !== "undefined" && document.body.innerText.length > 50).catch(() => false);
    if (!ok) await new Promise((r) => setTimeout(r, 1000));
  }
  if (ok) break;
  await s.browser.close().catch(() => undefined);
  s = null;
}
if (!s) throw new Error("the app page never got its IPC");
await s.invoke("settings_set", { onboarded: true, language: "en" });
await s.page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
await s.page.reload();
await s.page.waitForTimeout(3000);
const fixtures = path.join(DESKTOP, "crates", "msd-ingest", "tests", "fixtures", "exports");
const files = readdirSync(fixtures).filter((f) => /^transcript-.*\.(json|md|srt)$/.test(f) && !f.endsWith(".expected.json")).map((f) => path.join(fixtures, f));
const imported = await s.invoke("import_files", { paths: files });
await s.browser.close().catch(() => undefined);
const items = Array.isArray(imported.value) ? imported.value : [];
console.log(`READY ${JSON.stringify({ pid: child.pid, work, app, cdpPort, mode, layout, imported: items.map((i) => i.verdict), env })}`);
process.exit(0);
