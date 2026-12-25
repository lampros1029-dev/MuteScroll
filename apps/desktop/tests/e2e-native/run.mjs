#!/usr/bin/env node
// Native end-to-end suite for MuteScroll Desktop: the real app (debug or release build with the
// embedded UI) in a fake profile, driven over WebView2's debugging port.
//
//   node tests/e2e-native/run.mjs --app <MuteScrollDesktop.exe> [--bridge <mutescroll-desktop-mcp.exe>]
//        [--runtime real|fake|none] [--fake-server <msd-fake-llama-server.exe> --launcher <launcher.exe>]
//        [--work <dir>] [--cdp-port 9333] [--keep]
//
// --runtime defaults to `real` when MSD_E2E_REAL=1 (dev PC; the runtime and models come from
// MSD_E2E_COMPONENTS), else `fake` when --fake-server is given (CI), else `none`.
// The app exe (and the bridge next to it, unless --bridge) is copied into <work>\app, so a fake
// runtime can sit next to it without touching the build folder. Output: MSD_E2E_OUT (default
// tests/e2e-native/out): report.json, screenshots, app logs.
// Exit code 1 when a check fails.
import { copyFileSync, cpSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { newProcesses, processes, quitApp, startApp } from "./app.mjs";
import { askInUi, connect, DESKTOP, installCspWatch, LOGS, nav, OUT, waitChatReady } from "./lib.mjs";
import { mcpFlow } from "./mcp-client.mjs";
import { makeProfile, realConfigState } from "./profile.mjs";
import { layoutRuntime } from "./runtime-layout.mjs";
import { pinnedToolsHash, toolsHash } from "../mcp-conformance/lib.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const appExe = path.resolve(arg("app", process.env.MSD_E2E_APP || ""));
const bridgeArg = arg("bridge");
const fakeServer = arg("fake-server") ? path.resolve(arg("fake-server")) : null;
const launcher = arg("launcher") ? path.resolve(arg("launcher")) : null;
const mode = arg("runtime", process.env.MSD_E2E_REAL === "1" ? "real" : fakeServer ? "fake" : "none");
const cdpPort = arg("cdp-port", process.env.MSD_E2E_CDP_PORT || "9333");
let work = path.resolve(arg("work", process.env.MSD_E2E_WORK || path.join(OUT, `work-${Date.now()}`)));
const keep = process.argv.includes("--keep");
process.env.MSD_E2E_CDP_PORT = cdpPort;

const results = [];
function check(name, ok, detail = "") {
  const line = `${ok ? "PASS" : "FAIL"} ${name}${detail ? ` (${detail})` : ""}`;
  results.push({ name, ok: Boolean(ok), detail });
  console.log(line);
}
const note = (text) => {
  results.push({ name: text, ok: true, note: true });
  console.log(`NOTE ${text}`);
};

if (!existsSync(appExe)) throw new Error(`--app not found: ${appExe}`);
const fixtures = path.join(DESKTOP, "crates", "msd-ingest", "tests", "fixtures", "exports");
const IMPORTS = [
  "transcript-job_0f1e2d3c-4b5a-4968-8776-655443322110.json",
  "transcript-job_11111111-2222-4333-8444-555555555555.md",
  "transcript-job_22222222-3333-4444-8555-666666666666.srt",
].map((f) => path.join(fixtures, f));

// Another MuteScroll Desktop on this PC would take the single-instance lock: wait for it.
for (let i = 0; processes(["MuteScrollDesktop.exe"]).length && i < 60; i += 1) {
  if (i === 0) console.log("another MuteScroll Desktop is running; waiting up to 10 minutes");
  await new Promise((r) => setTimeout(r, 10000));
}
if (processes(["MuteScrollDesktop.exe"]).length) throw new Error("another MuteScroll Desktop is still running");

// WebView2 helper processes of an earlier run can hold its profile for a minute or two after the
// app quit; then this run uses a new folder next to it.
try {
  rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 });
} catch (err) {
  work = `${work}-${Date.now()}`;
  console.log(`NOTE the old work folder is still in use (${err.code}); using ${work}`);
}
const appDir = path.join(work, "app");
mkdirSync(appDir, { recursive: true });
const app = path.join(appDir, path.basename(appExe));
copyFileSync(appExe, app);
const bridgeSrc = bridgeArg ? path.resolve(bridgeArg) : path.join(path.dirname(appExe), "mutescroll-desktop-mcp.exe");
if (existsSync(bridgeSrc)) copyFileSync(bridgeSrc, path.join(appDir, "mutescroll-desktop-mcp.exe"));
const env = makeProfile(work, { cdpPort });
const realBefore = realConfigState();
const before = processes();
note(`runtime ${mode}: ${layoutRuntime({ mode, appDir, dataRoot: env.MSD_DATA_ROOT, fakeServer, launcher })}`);

let child = null;
let s = null;
try {
  const started = Date.now();
  child = await startApp({ exe: app, env, cdpPort, tag: mode });
  check("the app window opens on tauri.localhost", true, `${((Date.now() - started) / 1000).toFixed(1)} s`);
  // A first start creates the WebView2 profile and can replace the page once: reconnect until
  // the page has the IPC and has rendered.
  let ipc = false;
  for (let attempt = 0; attempt < 6 && !ipc; attempt += 1) {
    s = await connect(cdpPort);
    for (let i = 0; i < 15 && !ipc; i += 1) {
      ipc = await s.page.evaluate(() => typeof window.__TAURI_INTERNALS__ !== "undefined" && document.body.innerText.length > 50).catch(() => false);
      if (!ipc) await new Promise((r) => setTimeout(r, 1000));
    }
    if (!ipc) await s.browser.close().catch(() => undefined);
  }
  const { page } = s;
  check("the page has the Tauri IPC", ipc);
  check("the title is MuteScroll Desktop", /MuteScroll Desktop/.test(await page.title()), await page.title());
  await s.shot(`${mode}-01-first-start`);
  // A new profile opens on onboarding, in the PC's display language; finish onboarding the way its
  // last step does and pick English (the Greek UI is checked further down), then reload.
  const firstLanguage = (await s.invoke("settings_get")).value?.language;
  note(`first start: language ${firstLanguage}, screen text "${(await s.text()).replace(/\s+/g, " ").slice(0, 80)}"`);
  // Without models nothing may start a 1.6 GB download on a CI runner: offline mode first.
  if (mode === "none") await s.invoke("settings_set", { offline: true });
  const onboarded = await s.invoke("settings_set", { onboarded: true, language: "en" });
  check("onboarding can be completed", onboarded.ok, onboarded.ok ? "" : onboarded.error);
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
  await page.reload();
  await page.getByRole("button", { name: "Search", exact: true }).first().waitFor({ timeout: 30000 });
  await installCspWatch(page);
  await s.shot(`${mode}-01-home`);

  // Import one export of each of three jobs.
  const imported = await s.invoke("import_files", { paths: IMPORTS });
  const items = Array.isArray(imported.value) ? imported.value : imported.value?.items || [];
  check("import_files adds the three fixture exports", imported.ok && items.length === 3 && items.every((i) => i.verdict && i.verdict !== "rejected"), imported.ok ? items.map((i) => `${i.file}: ${i.verdict}`).join(", ") : imported.error);

  // Search in the UI, then the no-match hint.
  await nav(page, "Search");
  const box = page.getByRole("searchbox").first();
  await box.fill("pricing fee");
  await box.press("Enter");
  await page.waitForTimeout(2500);
  const searchText = await page.locator("body").innerText();
  check("Search finds the pricing passage with its timestamp", /pricing/i.test(searchText) && /00:0\d/.test(searchText), searchText.replace(/\s+/g, " ").slice(0, 160));
  await s.shot(`${mode}-02-search`);
  await box.fill("zebra quokka xylophone");
  await box.press("Enter");
  await page.waitForTimeout(2500);
  const none = await page.locator("body").innerText();
  check("a search with no match shows the hint, not the assistant note", none.includes("Your transcripts may not cover this.") && !none.includes("Tell the user"));
  const greekHits = await s.invoke("search_query", { query: "οικονομία" });
  check("Greek search finds the Greek transcript", greekHits.ok && (greekHits.value?.results || []).some((r) => /οικονομ/i.test(`${r.title} ${r.text}`)), `${(greekHits.value?.results || []).length} results`);

  // The ranking model loads in the background; search never waits for it. Once it is there, a
  // search says it ordered the results and gives each a score.
  if (mode !== "none") {
    let ranked = null;
    const rankStarted = Date.now();
    for (let i = 0; i < (mode === "real" ? 180 : 60); i += 1) {
      ranked = (await s.invoke("search_query", { query: "pricing fee", rerank: true })).value;
      if (ranked?.rerank_mode === "on") break;
      await page.waitForTimeout(1000);
    }
    const scores = (ranked?.results || []).map((r) => r.rerank_score);
    check("the ranking model orders a search", ranked?.rerank_mode === "on" && scores.some((n) => typeof n === "number"), `${ranked?.rerank_mode} after ${((Date.now() - rankStarted) / 1000).toFixed(0)} s, scores ${scores.map((n) => (typeof n === "number" ? n.toFixed(2) : "-")).join(" ")}`);
  }

  // Ask.
  await nav(page, "Ask");
  if (mode === "none") {
    const body = await page.locator("body").innerText();
    check("without models Ask offers the downloads and search", /Show downloads|Search now|Search instead/.test(body), body.replace(/\s+/g, " ").slice(0, 160));
  } else {
    const ready = await waitChatReady(s, mode === "real" ? 300 : 120);
    check("the answer model becomes ready", Boolean(ready), ready ? `${ready.model ?? ""} ${ready.running ?? ""}` : "chat_status never ready");
    // chat_status is ready as soon as the model can be used; the server may still be loading it.
    // Ask once the runtime reports the chat server ready (a question during the load is a
    // separate case: on a busy PC it timed out after 34 s while the model loaded).
    const loadStarted = Date.now();
    let chatRuntime = null;
    for (let i = 0; i < (mode === "real" ? 300 : 120); i += 1) {
      chatRuntime = (await s.invoke("runtime_status")).value;
      if (chatRuntime?.chat === "ready") break;
      await page.waitForTimeout(1000);
    }
    note(`chat server ${chatRuntime?.chat} after ${((Date.now() - loadStarted) / 1000).toFixed(0)} s more (device ${chatRuntime?.chat_device})`);
    const done = ready ? await askInUi(page, "What fee do they talk about, and how much did costs go up?", { timeoutMs: mode === "real" ? 300000 : 90000 }) : null;
    const deltas = await page.evaluate(() => (window.__ev || []).filter((x) => x.e === "chat://delta").length);
    const answered = Boolean(done) && deltas > 0 && !["failed", "timeout", "no_model"].includes(done.status);
    const runtimeNow = answered ? null : (await s.invoke("runtime_status")).value;
    check("an answer streams and finishes", answered, done ? `${done.status}, ${deltas} deltas: ${String(done.text).slice(0, 120)}${runtimeNow ? `; runtime ${JSON.stringify(runtimeNow)}` : ""}` : "no chat://done");
    if (mode === "real") check("the real answer cites a source", (done?.sources || []).length > 0 && done.status === "answered", `${(done?.sources || []).length} sources`);
    const again = await page.getByRole("button", { name: "Ask again" }).count();
    note(`answer actions: Ask again ${again}, Search for this instead ${await page.getByRole("button", { name: "Search for this instead" }).count()}`);
    await s.shot(`${mode}-03-ask`);
  }

  // Greek UI.
  await s.invoke("settings_set", { language: "el" });
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "el"));
  await page.reload();
  await page.waitForTimeout(4000);
  await installCspWatch(page);
  await nav(page, "Ερώτηση");
  const el = await page.locator("body").innerText();
  check("the Greek UI shows Greek navigation and no English default profile", /Βιβλιοθήκες/.test(el) && !el.includes("Ask my transcripts"), el.replace(/\s+/g, " ").slice(0, 120));
  await s.shot(`${mode}-04-greek-ask`);
  await s.invoke("settings_set", { language: "en" });
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
  await page.reload();
  await page.waitForTimeout(4000);
  await installCspWatch(page);

  // Offline mode banner and its Turn off button.
  await nav(page, "Components");
  await s.invoke("settings_set", { offline: true });
  await page.evaluate(() => window.dispatchEvent(new Event("ms-settings-changed")));
  await page.waitForTimeout(1500);
  check("offline mode shows its banner", (await page.locator("body").innerText()).includes("Offline mode is on."));
  await s.shot(`${mode}-05-offline`);
  await page.getByRole("button", { name: "Turn off offline mode" }).first().click().catch(() => {});
  await page.waitForTimeout(1500);
  check("Turn off offline mode turns it off", (await s.invoke("settings_get")).value?.offline === false);
  if (mode === "none") await s.invoke("settings_set", { offline: true });

  // An assistant through the real bridge, with the app's approval question answered in its dialog.
  await s.invoke("assistants_set_allowed", { allowed: true });
  const installedBridge = path.join(env.MSD_DATA_ROOT, "bin", "mutescroll-desktop-mcp.exe");
  const bridge = existsSync(installedBridge) ? installedBridge : path.join(appDir, "mutescroll-desktop-mcp.exe");
  check("the app put the bridge in the data folder", existsSync(installedBridge), installedBridge);
  let answeredInDialog = false;
  const report = await mcpFlow({
    bridge,
    env: { ...env, MSD_APP_EXE: app },
    client: "E2E Test Client",
    query: "pricing fee",
    onAsk: async (client) => {
      const allow = page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true });
      try {
        await allow.first().waitFor({ state: "visible", timeout: 20000 });
        await s.shot(`${mode}-06-assistant-question`);
        await allow.first().click();
        answeredInDialog = true;
      } catch {
        await s.invoke("assistants_decide_client", { client, allow: true });
      }
    },
    log: (line) => console.log(`  mcp: ${line}`),
  });
  check("the bridge initializes with mutescroll-library", report.initialize?.serverInfo?.name === "mutescroll-library", JSON.stringify(report.initialize?.serverInfo));
  check("tools/list through the bridge matches the pinned desktop hash", toolsHash(report.toolsRaw || []) === pinnedToolsHash());
  check("the first search asks the person in the app", Boolean(report.askedFirst), report.askedFirst ? report.askedFirst.slice(0, 100) : "");
  check("the approval question was answered in the app's dialog", answeredInDialog);
  check("search through the bridge returns the passage", report.search?.isError === false && report.search.count > 0, JSON.stringify(report.search));
  check("fetch through the bridge returns the passage", report.fetch && report.fetch.isError === false && report.fetch.id === report.search?.first?.id, JSON.stringify(report.fetch));
  check("the bridge writes only JSON-RPC to stdout and exits 0", (report.nonJson || []).length === 0 && report.exitCode === 0, `exit ${report.exitCode}`);

  const problems = await s.problems();
  check("no console errors", problems.consoleErrors.length === 0 && problems.logErrors.length === 0, [...problems.consoleErrors, ...problems.logErrors].slice(0, 3).join(" | "));
  check("no CSP violations", problems.csp.length === 0, problems.csp.slice(0, 3).join(" | "));
  await s.browser.close().catch(() => undefined);
  s = null;
} catch (err) {
  check("suite ran to the end", false, err.stack || err.message);
} finally {
  if (s) await s.browser.close().catch(() => undefined);
  if (child) {
    const quit = await quitApp({ exe: app, env, child });
    check("the app quits with --quit-running", quit.quit, `exit ${quit.code}`);
    await new Promise((r) => setTimeout(r, 5000));
    const left = newProcesses(before);
    check("no app, bridge or runtime process is left", left.length === 0, left.map((p) => `${p.image} ${p.pid}`).join(", "));
  }
  const realAfter = realConfigState();
  check("real assistant configs are unchanged", JSON.stringify(realAfter) === JSON.stringify(realBefore), realAfter.filter((x, i) => x !== realBefore[i]).join("; "));
  writeFileSync(path.join(OUT, `report-${mode}.json`), JSON.stringify({ mode, app: appExe, work, at: new Date().toISOString(), results }, null, 1));
  // The app's own logs from the throw-away data root, before the work folder goes (a start that
  // never shows its page leaves nothing on stdout).
  const appLogs = path.join(env.MSD_DATA_ROOT, "logs");
  if (existsSync(appLogs)) {
    try {
      cpSync(appLogs, path.join(LOGS, `data-root-${mode}`), { recursive: true });
    } catch (err) {
      console.log(`NOTE the app logs could not be copied (${err.code})`);
    }
  }
  if (!keep) {
    try {
      rmSync(work, { recursive: true, force: true, maxRetries: 30, retryDelay: 2000 });
    } catch (err) {
      console.log(`NOTE ${work} is still in use (${err.code}); remove it later`);
    }
  }
}
const failed = results.filter((r) => !r.ok);
console.log(failed.length ? `e2e-native (${mode}): ${failed.length} check(s) failed` : `e2e-native (${mode}): ok, ${results.filter((r) => !r.note).length} checks`);
process.exit(failed.length ? 1 : 0);
