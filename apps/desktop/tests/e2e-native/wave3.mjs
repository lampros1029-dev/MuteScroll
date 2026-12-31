#!/usr/bin/env node
// Wave-3 native checks of the real MuteScroll Desktop (debug build with the embedded UI): the
// features the wave-3 groups added, each through the app's own UI where it has one, with
// screenshots, plus the core journey. Files are picked in the app's native dialog through UI
// Automation (tools/pick-files.ps1). It reuses the harness in this folder (fake profile, CDP,
// processes) and the debug build's test seams (MSD_TEST_SEAMS, src-tauri/src/testseam.rs).
//
//   node tests/e2e-native/wave3.mjs --app <MuteScrollDesktop.exe> [--updater-app <exe>]
//        [--phase core,stopload,integrity,net,repair,move,webview2,updater] [--cdp-port 9333]
//
// MSD_E2E_OUT is the run folder (screenshots in <out>\shots, report-wave3.json). Real models
// come from MSD_E2E_COMPONENTS (the core root's components folder is a junction to it; Repair
// works on hard links, never on that folder). Every app runs in a fake profile; the real
// assistant configs are hashed before and after (read only). Registry: Move data uses a
// throw-away HKCU\Software\MuteScroll\DesktopTest-* key that the run deletes; the run checks
// that HKCU\Software\MuteScroll\Desktop is never created.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, rmdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import { newProcesses, processes, quitApp, startApp } from "./app.mjs";
import { askInUi, connect, DESKTOP, E2E_DIR, installCspWatch, listen, nav, OUT, SHOTS, waitChatReady } from "./lib.mjs";
import { mcpFlow } from "./mcp-client.mjs";
import { makeProfile, realConfigState } from "./profile.mjs";
import { layoutRuntime } from "./runtime-layout.mjs";
import { pinnedToolsHash, toolsHash } from "../mcp-conformance/lib.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const APP = path.resolve(arg("app", process.env.MSD_E2E_APP || ""));
const UPDATER_APP = arg("updater-app") ? path.resolve(arg("updater-app")) : null;
const PHASES = arg("phase", "core,stopload,integrity,net,repair,move,webview2,updater").split(",");
const CDP = arg("cdp-port", process.env.MSD_E2E_CDP_PORT || "9333");
const COMPONENTS = process.env.MSD_E2E_COMPONENTS || "";
const FEED_PORT = arg("feed-port", "47811");
process.env.MSD_E2E_CDP_PORT = CDP;
const FIXTURES = path.join(DESKTOP, "crates", "msd-ingest", "tests", "fixtures", "exports");
const JSON_FIXTURE = path.join(FIXTURES, "transcript-job_0f1e2d3c-4b5a-4968-8776-655443322110.json");
const IMPORTS = [
  JSON_FIXTURE,
  path.join(FIXTURES, "transcript-job_11111111-2222-4333-8444-555555555555.md"),
  path.join(FIXTURES, "transcript-job_22222222-3333-4444-8555-666666666666.srt"),
];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** A command with a time limit (a command that never answers fails the check instead of the run). */
const within = (promise, ms, what) => Promise.race([promise, sleep(ms).then(() => ({ ok: false, error: `${what}: no answer in ${ms / 1000} s` }))]);

const results = [];
const check = (name, ok, detail = "") => {
  results.push({ name, ok: Boolean(ok), detail: String(detail).slice(0, 600) });
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` (${String(detail).slice(0, 300)})` : ""}`);
};
const note = (text) => {
  results.push({ name: text, ok: true, note: true });
  console.log(`NOTE ${text}`);
};
const flat = (t) => String(t || "").replace(/\s+/g, " ");

function regKeyExists(key) {
  return spawnSync("reg", ["query", `HKCU\\${key}`], { windowsHide: true }).status === 0;
}
const APP_KEY = "Software\\MuteScroll\\Desktop";
const PARENT_KEY = "Software\\MuteScroll";
/** The key exists and holds no values and no subkeys (`reg query` lists only its own name). */
function regKeyEmpty(key) {
  const out = spawnSync("reg", ["query", `HKCU\\${key}`], { encoding: "utf8", windowsHide: true });
  if (out.status !== 0) return false;
  return out.stdout.split(/\r?\n/).filter((l) => l.trim()).length <= 1;
}

/** Names in a zip file (central directory). */
function zipNames(file) {
  const b = readFileSync(file);
  let eocd = -1;
  for (let i = b.length - 22; i >= Math.max(0, b.length - 65557); i -= 1) {
    if (b.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) return [];
  const count = b.readUInt16LE(eocd + 10);
  let at = b.readUInt32LE(eocd + 16);
  const names = [];
  for (let n = 0; n < count && b.readUInt32LE(at) === 0x02014b50; n += 1) {
    const nameLen = b.readUInt16LE(at + 28);
    const extra = b.readUInt16LE(at + 30);
    const comment = b.readUInt16LE(at + 32);
    names.push(b.subarray(at + 46, at + 46 + nameLen).toString("utf8"));
    at += 46 + nameLen + extra + comment;
  }
  return names;
}

/** Lines of the app's log files under <root>\logs that match `re`. */
function logLines(root, re) {
  const dir = path.join(root, "logs");
  if (!existsSync(dir)) return [];
  const out = [];
  for (const f of readdirSync(dir).filter((f) => /^app.*\.log/.test(f))) {
    for (const line of readFileSync(path.join(dir, f), "utf8").split(/\r?\n/)) if (re.test(line)) out.push(line);
  }
  return out;
}

/** A fresh run folder with the app (and its bridge) copied in, a fake profile and a seam file. */
function prepareRun(work, { exe = APP, dataRoot = true, seams = {} } = {}) {
  try {
    rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 1000 });
  } catch (err) {
    work = `${work}-${Date.now()}`;
    note(`old folder in use (${err.code}); using ${work}`);
  }
  const appDir = path.join(work, "app");
  mkdirSync(appDir, { recursive: true });
  const app = path.join(appDir, "MuteScrollDesktop.exe");
  copyFileSync(exe, app);
  const bridge = path.join(path.dirname(exe), "mutescroll-desktop-mcp.exe");
  if (existsSync(bridge)) copyFileSync(bridge, path.join(appDir, "mutescroll-desktop-mcp.exe"));
  const env = makeProfile(work, { cdpPort: CDP });
  if (!dataRoot) {
    rmSync(env.MSD_DATA_ROOT, { recursive: true, force: true });
    delete env.MSD_DATA_ROOT;
  }
  const seamFile = path.join(work, "seams.json");
  writeFileSync(seamFile, JSON.stringify(seams));
  env.MSD_TEST_SEAMS = seamFile;
  return { work, app, appDir, env, seamFile, root: env.MSD_DATA_ROOT || path.join(env.LOCALAPPDATA, "MuteScrollDesktop") };
}
const setSeams = (run, seams) => writeFileSync(run.seamFile, JSON.stringify(seams));

async function open(run, tag) {
  const child = await startApp({ exe: run.app, env: run.env, cdpPort: CDP, tag });
  let s = null;
  let ipc = false;
  for (let attempt = 0; attempt < 6 && !ipc; attempt += 1) {
    s = await connect(CDP);
    for (let i = 0; i < 20 && !ipc; i += 1) {
      ipc = await s.page.evaluate(() => typeof window.__TAURI_INTERNALS__ !== "undefined" && document.body.innerText.length > 30).catch(() => false);
      if (!ipc) await sleep(1000);
    }
    if (!ipc) await s.browser.close().catch(() => undefined);
  }
  if (!ipc) throw new Error(`${tag}: the page never had the IPC`);
  await installCspWatch(s.page);
  await listen(s.page);
  return { child, s };
}

async function closeRun(run, ctx, tag) {
  if (ctx?.s) {
    const problems = await ctx.s.problems().catch(() => ({ consoleErrors: [], logErrors: [], csp: [] }));
    check(`${tag}: no console errors`, problems.consoleErrors.length === 0 && problems.logErrors.length === 0, [...problems.consoleErrors, ...problems.logErrors].slice(0, 3).join(" | "));
    check(`${tag}: no CSP violations`, problems.csp.length === 0, problems.csp.slice(0, 3).join(" | "));
    await ctx.s.browser.close().catch(() => undefined);
  }
  if (ctx?.child) {
    const quit = await quitApp({ exe: run.app, env: run.env, child: ctx.child });
    check(`${tag}: --quit-running ends the app`, quit.quit, `exit ${quit.code}`);
  } else {
    spawnSync(run.app, ["--quit-running"], { env: { ...process.env, ...run.env }, timeout: 30000, windowsHide: true });
  }
  for (let i = 0; i < 20 && processes().length; i += 1) await sleep(1000);
  const left = processes();
  check(`${tag}: no app, bridge or runtime process is left`, left.length === 0, left.map((p) => `${p.image} ${p.pid}`).join(", "));
}

/**
 * "Choose files" on Add transcripts, then the files picked in the app's native dialog through UI
 * Automation (tools/pick-files.ps1). Returns the screen text once the import report shows.
 */
async function chooseFiles(s, pid, folder, names) {
  const { page } = s;
  await page.getByRole("button", { name: /^(Choose files|Επιλογή αρχείων)$/ }).first().click();
  const res = spawnSync(
    "powershell",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(E2E_DIR, "tools", "pick-files.ps1"), "-AppPid", String(pid), "-Folder", folder, "-Names", names.join("|")],
    { encoding: "utf8", windowsHide: true, timeout: 90000 },
  );
  const picked = res.status === 0;
  if (!picked) note(`native dialog: ${flat(res.stdout)} ${flat(res.stderr).slice(0, 200)}`);
  for (let i = 0; i < 60; i += 1) {
    const busy = await page.getByRole("button", { name: /^(Choose files|Επιλογή αρχείων)$/ }).first().getAttribute("aria-busy").catch(() => null);
    if (busy !== "true") break;
    await sleep(500);
  }
  await sleep(1500);
  return { picked, text: flat(await s.text()) };
}

async function setLanguage(s, lang) {
  await s.invoke("settings_set", { language: lang });
  await s.page.evaluate((l) => localStorage.setItem("ms_desktop_language", l), lang);
  await s.page.reload();
  await sleep(3500);
  await installCspWatch(s.page);
  await listen(s.page);
}

async function onboard(s, tag) {
  const { page } = s;
  await s.shot(`${tag}-01-onboarding`);
  // the language picker (a Selector) is the only combobox of the first step
  await page.getByRole("combobox").first().click({ timeout: 5000 }).catch(() => undefined);
  await page.getByRole("option", { name: "English", exact: true }).click({ timeout: 5000 }).catch(() => undefined);
  await sleep(800);
  const order = ["Continue", "Start", "Skip for now", "Go to Home"];
  for (let i = 0; i < 8; i += 1) {
    if ((await s.invoke("settings_get")).value?.onboarded) break;
    let clicked = false;
    for (const name of order) {
      const b = page.getByRole("button", { name, exact: true });
      if ((await b.count()) && (await b.first().isVisible())) {
        await b.first().click().catch(() => undefined);
        clicked = name;
        break;
      }
    }
    if (i === 1) await s.shot(`${tag}-01-onboarding-step2`);
    if (!clicked) break;
    note(`onboarding: clicked ${clicked}`);
    await sleep(1200);
  }
  let onboarded = (await s.invoke("settings_get")).value?.onboarded === true;
  check(`${tag}: onboarding finishes through its own buttons`, onboarded);
  if (!onboarded) {
    await s.invoke("settings_set", { onboarded: true, language: "en" });
    onboarded = true;
  }
  await s.invoke("settings_set", { language: "en" });
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
  await page.reload();
  await page.getByRole("button", { name: "Search", exact: true }).first().waitFor({ timeout: 30000 });
  await installCspWatch(page);
  await listen(page);
}

// ------------------------------------------------------------------------------------- phases

async function phaseCore() {
  const run = prepareRun(path.join(OUT, "core-run"));
  // The task's data root: <out>\root with its components folder a junction to the dev models.
  run.root = path.join(OUT, "root");
  // The junction goes first, on its own (rmdir never deletes what a junction points to).
  const junction = path.join(run.root, "components");
  if (existsSync(junction) && lstatSync(junction).isSymbolicLink()) rmdirSync(junction);
  rmSync(run.root, { recursive: true, force: true, maxRetries: 10, retryDelay: 1000 });
  mkdirSync(run.root, { recursive: true });
  run.env.MSD_DATA_ROOT = run.root;
  symlinkSync(COMPONENTS, path.join(run.root, "components"), "junction");
  note(`core root ${run.root}, components junction to ${COMPONENTS}`);
  const ctx = await open(run, "core");
  const { s } = ctx;
  const { page } = s;
  try {
    await onboard(s, "core");
    await s.shot("core-01-home");

    // Import three exports with Choose files and the native dialog.
    const pid = ctx.child.pid;
    await nav(page, "Add transcripts");
    const first = await chooseFiles(s, pid, FIXTURES, IMPORTS.map((f) => path.basename(f)));
    await s.shot("core-02-import");
    const list1 = (await s.invoke("transcript_list")).value || [];
    check("core: three exports import through Choose files", first.picked && list1.length === 3, `${list1.length} transcripts; ${first.text.match(/Added.{0,160}|\d+ added.{0,160}/i)?.[0] || first.text.slice(0, 200)}`);

    // Near duplicate: the JSON transcript again as a TXT copy (no job id, a sentence added).
    const inputs = path.join(run.work, "inputs");
    mkdirSync(inputs, { recursive: true });
    const lines = (JSON.parse(readFileSync(JSON_FIXTURE, "utf8")).transcript_text || "").split("\n");
    const txt1 = path.join(inputs, "Pricing interview copy.txt");
    writeFileSync(txt1, `${lines.join("\n")} Goodbye.\n`);
    await chooseFiles(s, pid, inputs, [path.basename(txt1)]);
    const merge = page.getByRole("button", { name: "Merge", exact: true });
    const asked = await merge.first().waitFor({ state: "visible", timeout: 15000 }).then(() => true).catch(() => false);
    const promptText = flat(await s.text());
    check("core: a TXT copy of the JSON transcript gets the near-duplicate prompt", asked && promptText.includes("Looks like the same transcript"), promptText.match(/Looks like the same transcript.{0,160}/)?.[0] || promptText.slice(0, 200));
    await s.shot("core-03-near-duplicate");
    if (asked) {
      await merge.first().click();
      await sleep(1500);
      const merged = flat(await s.text());
      const list2 = (await s.invoke("transcript_list")).value || [];
      check("core: Merge folds the copy into the transcript already there", merged.includes("Merged into") && list2.length === 3, `${list2.length} transcripts`);
      await s.shot("core-03-merged");
    }
    const txt2 = path.join(inputs, "Pricing interview notes.txt");
    writeFileSync(txt2, `${lines.join("\n")} See you next week.\n`);
    await chooseFiles(s, pid, inputs, [path.basename(txt2)]);
    const keep = page.getByRole("button", { name: "Keep both", exact: true });
    const asked2 = await keep.first().waitFor({ state: "visible", timeout: 15000 }).then(() => true).catch(() => false);
    if (asked2) {
      await keep.first().click();
      await sleep(1500);
    }
    const list3 = (await s.invoke("transcript_list")).value || [];
    check("core: Keep both keeps the second copy", asked2 && flat(await s.text()).includes("Both transcripts stay.") && list3.length === 4, `${list3.length} transcripts`);
    await s.shot("core-03-kept-both");

    // Search.
    await nav(page, "Search");
    const box = page.getByRole("searchbox").first();
    await box.fill("pricing fee");
    await box.press("Enter");
    await sleep(2500);
    const found = flat(await s.text());
    check("core: Search finds the passage with its timestamp", /pricing/i.test(found) && /00:0\d/.test(found), found.slice(0, 160));
    await s.shot("core-04-search");

    // A cited answer.
    await nav(page, "Ask");
    const ready = await waitChatReady(s, 300);
    let chat = null;
    const t0 = Date.now();
    for (let i = 0; i < 300; i += 1) {
      chat = (await s.invoke("runtime_status")).value;
      if (chat?.chat === "ready") break;
      await sleep(1000);
    }
    note(`answer model: chat_status ${ready ? "ready" : "not ready"}, server ${chat?.chat} on ${chat?.chat_device} after ${Math.round((Date.now() - t0) / 1000)} s`);
    const done = await askInUi(page, "What fee do they talk about, and how much did costs go up?", { timeoutMs: 300000 });
    check("core: the answer streams, finishes and cites a source", done && done.status === "answered" && (done.sources || []).length > 0, done ? `${done.status}, ${(done.sources || []).length} sources: ${flat(done.text).slice(0, 140)}` : "no chat://done");
    await s.shot("core-05-answer");

    // Stop while it streams.
    await page.evaluate(() => (window.__ev = []));
    const q = page.getByRole("textbox", { name: /Ask about|Ρώτα/ }).first();
    await q.fill("What did they say about the costs and the taxes, and what does the fee mean for listeners?");
    await q.press("Enter");
    let stopped = null;
    let stopAt = null;
    for (let i = 0; i < 1200 && !stopped; i += 1) {
      const ev = await page.evaluate(() => window.__ev || []);
      if (!stopAt && ev.some((x) => x.e === "chat://delta")) {
        await page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first().click({ timeout: 3000 }).catch(() => undefined);
        stopAt = Date.now();
      }
      stopped = ev.find((x) => x.e === "chat://done")?.p || null;
      await sleep(100);
    }
    check("core: Stop ends a streaming answer", stopped && stopped.status === "stopped" && stopAt && Date.now() - stopAt < 5000, stopped ? `${stopped.status} ${Date.now() - (stopAt || Date.now())} ms after Stop` : "no done");
    await s.shot("core-06-stopped");

    // A summary of one transcript from Libraries.
    await page.evaluate(() => (window.__ev = []));
    await nav(page, "Libraries");
    await page.getByText("Pricing interview", { exact: true }).first().click().catch(() => undefined);
    await sleep(1500);
    await page.getByRole("button", { name: /^(Summarize this transcript|Summarize)/ }).first().click().catch(() => undefined);
    let sum = null;
    for (let i = 0; i < 1800 && !sum; i += 1) {
      sum = (await page.evaluate(() => window.__ev || [])).find((x) => x.e === "chat://done")?.p || null;
      await sleep(200);
    }
    check("core: a summary finishes with cited points", sum && sum.status === "answered", sum ? `${sum.status}: ${flat(sum.text).slice(0, 140)}` : "no done");
    await s.shot("core-07-summary");

    // Import errors in Greek.
    await setLanguage(s, "el");
    await nav(page, "Προσθήκη");
    const empty = path.join(inputs, "empty.txt");
    writeFileSync(empty, "   \n\n");
    const notTranscript = path.join(inputs, "settings.json");
    writeFileSync(notTranscript, JSON.stringify({ theme: "dark", volume: 7 }));
    const binary = path.join(inputs, "photo.txt");
    writeFileSync(binary, Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0, 0xff, 0xfe, 0, 1, 2, 3]));
    const picked = await chooseFiles(s, pid, inputs, [empty, notTranscript, binary].map((f) => path.basename(f)));
    const errorsEl = picked.text;
    await s.shot("core-08-import-errors-el");
    const greekReasons = [
      "Δεν βρέθηκαν γραμμές απομαγνητοφώνησης",
      "δεν είναι απομαγνητοφώνηση του MuteScroll",
      "δεν είναι κείμενο",
    ].filter((t) => errorsEl.includes(t));
    check("core: import errors read in Greek", picked.picked && greekReasons.length >= 2 && !/No transcript lines|not a MuteScroll transcript/.test(errorsEl), errorsEl.slice(0, 300));
    await setLanguage(s, "en");

    // Battery (seam): background embedding pauses for the battery and resumes on AC.
    setSeams(run, { on_battery: true });
    await sleep(13000);
    const paused = logLines(run.root, /background embedding paused: on battery/);
    check("core: on battery (seam) background embedding pauses", paused.length >= 1, paused.at(-1) || "no log line");
    await s.invoke("settings_set", { embed_on_battery: true });
    await sleep(1500);
    const resumedBySetting = logLines(run.root, /background embedding resumed: on AC power/);
    check("core: 'embed on battery' in Settings resumes it", resumedBySetting.length >= 1, resumedBySetting.at(-1) || "no log line");
    await s.invoke("settings_set", { embed_on_battery: false });
    await sleep(1500);
    setSeams(run, { on_battery: false });
    await sleep(13000);
    const pauses = logLines(run.root, /background embedding paused: on battery/).length;
    const resumes = logLines(run.root, /background embedding resumed: on AC power/).length;
    check("core: back on AC power embedding resumes", resumes >= 2 && pauses >= 2, `${pauses} pauses, ${resumes} resumes`);
    await nav(page, "Settings");
    await page.getByText("Answers", { exact: true }).last().click().catch(() => undefined);
    await sleep(800);
    await s.shot("core-09-settings-battery");
    const answersText = flat(await s.text());
    await page.getByText("Network", { exact: true }).last().click().catch(() => undefined);
    await sleep(800);
    await s.shot("core-09-settings-metered");
    const networkText = flat(await s.text());
    check("core: Settings has the battery and metered switches", answersText.includes("Prepare meaning search on battery") && networkText.includes("Ask before downloading on a metered connection"), "");

    // An assistant through the real bridge, approved in the app's dialog.
    await s.invoke("assistants_set_allowed", { allowed: true });
    const bridge = existsSync(path.join(run.root, "bin", "mutescroll-desktop-mcp.exe")) ? path.join(run.root, "bin", "mutescroll-desktop-mcp.exe") : path.join(run.appDir, "mutescroll-desktop-mcp.exe");
    let answeredInDialog = false;
    const report = await mcpFlow({
      bridge,
      env: { ...run.env, MSD_APP_EXE: run.app },
      client: "Wave3 E2E Client",
      query: "pricing fee",
      onAsk: async (client) => {
        const allow = page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true });
        try {
          await allow.first().waitFor({ state: "visible", timeout: 20000 });
          await s.shot("core-10-assistant-approval");
          await allow.first().click();
          answeredInDialog = true;
        } catch {
          await s.invoke("assistants_decide_client", { client, allow: true });
        }
      },
      log: () => undefined,
    });
    check("core: the bridge serves mutescroll-library with the pinned tools", report.initialize?.serverInfo?.name === "mutescroll-library" && toolsHash(report.toolsRaw || []) === pinnedToolsHash());
    check("core: the approval was answered in the app's dialog and search works through the bridge", answeredInDialog && report.search?.isError === false && report.search.count > 0, JSON.stringify(report.search).slice(0, 200));

    // Backup and restore.
    const backupDir = path.join(run.work, "backups-out");
    mkdirSync(backupDir, { recursive: true });
    const made = await s.invoke("backup_create", { folder: backupDir });
    const file = made.value?.file || made.value?.path || readdirSync(backupDir).map((f) => path.join(backupDir, f)).find((f) => f.endsWith(".zip"));
    check("core: a backup is written", made.ok && file && existsSync(file), made.ok ? file : made.error);
    const victim = ((await s.invoke("transcript_list")).value || []).find((t) => /notes/i.test(t.title || ""));
    if (victim) await s.invoke("transcript_delete", { id: victim.id });
    const fewer = ((await s.invoke("transcript_list")).value || []).length;
    const restored = file ? await s.invoke("backup_restore", { file }) : { ok: false, error: "no file" };
    await sleep(3000);
    const after = ((await s.invoke("transcript_list")).value || []).length;
    check("core: restore brings the deleted transcript back", restored.ok && after === fewer + 1, restored.ok ? `${fewer} -> ${after}; ${JSON.stringify(restored.value).slice(0, 160)}` : restored.error);
    await nav(page, "Libraries");
    await s.shot("core-11-after-restore");

    // Diagnostics without and with crash files.
    const plain = await s.invoke("diag_create", { reveal: false, include_crash_dumps: false });
    const plainZip = plain.value?.path || plain.value?.file;
    const plainNames = plainZip && existsSync(plainZip) ? zipNames(plainZip) : [];
    check("core: diagnostics zip (no crash files) has the report and no dumps", plain.ok && plainNames.some((n) => /report\.json$/.test(n)) && !plainNames.some((n) => /\.dmp$/.test(n)), plainNames.join(", "));
    const logs = path.join(run.root, "logs");
    const stamp = "20261224-120000";
    writeFileSync(path.join(logs, `crash-${stamp}.dmp`), Buffer.concat([Buffer.from("MDMP"), Buffer.alloc(2048)]));
    writeFileSync(path.join(logs, `crash-${stamp}.txt`), "exception 0xC0000005 (test file)\n");
    const without = await s.invoke("diag_create", { reveal: false, include_crash_dumps: false });
    const withDumps = await s.invoke("diag_create", { reveal: false, include_crash_dumps: true });
    const withoutNames = zipNames(without.value?.path || without.value?.file || "");
    const withNames = zipNames(withDumps.value?.path || withDumps.value?.file || "");
    check("core: a crash dump goes into diagnostics only when asked", !withoutNames.some((n) => /\.dmp$/.test(n)) && withNames.some((n) => /crash-.*\.dmp$/.test(n)), `without: ${withoutNames.filter((n) => /crash/.test(n)).join(",") || "-"}; with: ${withNames.filter((n) => /crash/.test(n)).join(",")}`);
    await nav(page, "Help");
    await s.shot("core-12-help-diagnostics");
  } catch (err) {
    check("core: ran to the end", false, err.stack || err.message);
    await s.shot("core-99-error").catch(() => undefined);
  }
  await closeRun(run, ctx, "core");
  return run;
}

async function phaseStopLoad() {
  // The same root again: the start loads the answer model; a question asked during that load is
  // stopped at once, and the next one uses the same load.
  const run = prepareRun(path.join(OUT, "stopload-run"));
  run.root = path.join(OUT, "root");
  run.env.MSD_DATA_ROOT = run.root;
  const chatLog = path.join(run.root, "logs", "llama-chat.log");
  const startsBefore = existsSync(chatLog) ? (readFileSync(chatLog, "utf8").match(/start chat on/g) || []).length : 0;
  const ctx = await open(run, "stopload");
  const { s } = ctx;
  const { page } = s;
  try {
    // A new WebView2 profile has no saved UI language yet: English first (a reload is ~2 s).
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await installCspWatch(page);
    await listen(page);
    await page.getByRole("button", { name: "Ask", exact: true }).first().waitFor({ timeout: 30000 });
    await nav(page, "Ask");
    await waitChatReady(s, 120);
    const rt = (await s.invoke("runtime_status")).value;
    note(`stopload: runtime chat ${rt?.chat} when asking`);
    await page.evaluate(() => (window.__ev = []));
    const q = page.getByRole("textbox", { name: /Ask about|Ρώτα/ }).first();
    await q.fill("What fee do they talk about?");
    await q.press("Enter");
    await sleep(800);
    const loading = (await s.invoke("runtime_status")).value?.chat;
    await s.shot("stopload-00-asking");
    const stop = page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first();
    const clickable = await stop.waitFor({ state: "visible", timeout: 5000 }).then(() => true).catch(() => false);
    const t = Date.now();
    if (clickable) await stop.click({ timeout: 5000 }).catch(() => undefined);
    let done = null;
    for (let i = 0; i < 200 && !done; i += 1) {
      done = (await page.evaluate(() => window.__ev || [])).find((x) => x.e === "chat://done")?.p || null;
      await sleep(50);
    }
    const ms = Date.now() - t;
    const statuses = (await page.evaluate(() => window.__ev || [])).filter((x) => x.e === "chat://status").map((x) => x.p?.kind || x.p?.status).join(",");
    check("stopload: Stop during the model load returns at once", clickable && done && done.status === "stopped" && ms < 2500, `${done?.status} ${ms} ms after Stop (Stop visible: ${clickable}; chat server ${loading} at Stop; status events ${statuses})`);
    await s.shot("stopload-01-stopped");
    for (let i = 0; i < 300; i += 1) {
      if ((await s.invoke("runtime_status")).value?.chat === "ready") break;
      await sleep(1000);
    }
    const next = await askInUi(page, "What fee do they talk about?", { timeoutMs: 300000 });
    const startsAfter = existsSync(chatLog) ? (readFileSync(chatLog, "utf8").match(/start chat on/g) || []).length : 0;
    check("stopload: the next question answers on the same load", next && next.status === "answered" && startsAfter - startsBefore <= 1, `${next?.status}; chat starts this run ${startsAfter - startsBefore}`);
    await s.shot("stopload-02-next-answer");
  } catch (err) {
    check("stopload: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "stopload");
}

function corrupt(file) {
  const b = readFileSync(file);
  // Keep the 100-byte header, wreck the b-tree pages after the first one.
  for (let i = 4096; i < Math.min(b.length, 4096 * 6); i += 1) b[i] = (i * 31) & 0xff;
  writeFileSync(file, b);
}

async function phaseIntegrity() {
  const source = path.join(OUT, "root");
  const run = prepareRun(path.join(OUT, "integrity-run"));
  // A copy of the core root without the models (never the real files), then damage the copies.
  for (const entry of readdirSync(source)) {
    if (["components", "logs", "bin"].includes(entry)) continue;
    cpSync(path.join(source, entry), path.join(run.root, entry), { recursive: true });
  }
  corrupt(path.join(run.root, "corpus.sqlite"));
  corrupt(path.join(run.root, "catalog.sqlite"));
  for (const f of ["corpus.sqlite-wal", "catalog.sqlite-wal", "corpus.sqlite-shm", "catalog.sqlite-shm"]) rmSync(path.join(run.root, f), { force: true });
  // An unclean exit (a crash or power loss) leaves this marker; the check runs after one.
  writeFileSync(path.join(run.root, ".msd-running"), String(Date.now()));
  const sources = existsSync(path.join(run.root, "sources")) ? readdirSync(path.join(run.root, "sources")).length : 0;
  const ctx = await open(run, "integrity");
  const { s } = ctx;
  const { page } = s;
  try {
    const notices = (await s.invoke("app_notices")).value;
    check("integrity: the damaged databases are recovered at start", notices?.integrity?.kind, JSON.stringify(notices?.integrity));
    const corrupt = path.join(run.root, "backups", "corrupt");
    const moved = existsSync(corrupt) ? readdirSync(corrupt) : [];
    check("integrity: the damaged files are kept in backups\\corrupt", moved.some((f) => f.startsWith("corpus-")) && moved.some((f) => f.startsWith("catalog-")), moved.join(", "));
    await s.invoke("settings_set", { onboarded: true, language: "en", offline: true });
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await sleep(4000);
    await installCspWatch(page);
    await s.shot("integrity-01-notice");
    let hits = 0;
    for (let i = 0; i < 60 && hits === 0; i += 1) {
      hits = ((await s.invoke("search_query", { query: "pricing fee" })).value?.results || []).length;
      if (!hits) await sleep(1000);
    }
    const count = ((await s.invoke("transcript_list")).value || []).length;
    check("integrity: search works again from sources", hits > 0 && count === sources, `${hits} hits, ${count} transcripts from ${sources} sources`);
    await nav(page, "Search");
    await s.shot("integrity-02-search");
  } catch (err) {
    check("integrity: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "integrity");

  // A catalog whose header is gone after a clean exit (no running marker) is caught too.
  const run2 = prepareRun(path.join(OUT, "integrity2-run"));
  for (const entry of readdirSync(source)) {
    if (["components", "logs", "bin"].includes(entry)) continue;
    cpSync(path.join(source, entry), path.join(run2.root, entry), { recursive: true });
  }
  rmSync(path.join(run2.root, ".msd-running"), { force: true });
  const catalog = readFileSync(path.join(run2.root, "catalog.sqlite"));
  catalog.write("NOT A DATABASE!!", 0, "latin1");
  writeFileSync(path.join(run2.root, "catalog.sqlite"), catalog);
  for (const f of ["catalog.sqlite-wal", "catalog.sqlite-shm"]) rmSync(path.join(run2.root, f), { force: true });
  const ctx2 = await open(run2, "integrity2");
  try {
    const notices = (await ctx2.s.invoke("app_notices")).value;
    check("integrity: a damaged catalog header is recovered after a clean exit too", ["catalog_restored", "catalog_fresh"].includes(notices?.integrity?.kind), JSON.stringify(notices?.integrity));
    await ctx2.s.shot("integrity-03-clean-exit-header");
  } catch (err) {
    check("integrity2: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run2, ctx2, "integrity2");
}

async function phaseNet() {
  // No models on this root; a dead proxy keeps every download from reaching the internet.
  const run = prepareRun(path.join(OUT, "net-run"), { seams: { net_cost: "metered" } });
  const ctx = await open(run, "net");
  const { s } = ctx;
  const { page } = s;
  try {
    await s.invoke("settings_set", { onboarded: true, language: "en", proxy_mode: "manual", proxy_url: "http://127.0.0.1:9", offline: false });
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await sleep(4000);
    await installCspWatch(page);
    await listen(page);
    const net = (await s.invoke("components_network")).value;
    check("net: the metered seam reads as a metered connection", net?.cost === "metered" && net.downloads_wait === true, JSON.stringify(net));
    await s.invoke("components_start", { id: "answers" });
    await sleep(2000);
    const rows = (await s.invoke("components_list")).value || [];
    const held = rows.find((r) => r.id === "answers");
    check("net: a download on a metered connection waits with error_kind metered", held?.status === "waiting" && held.error_kind === "metered", `${held?.status} ${held?.error_kind}`);
    await nav(page, "Components");
    await sleep(1000);
    const metered = flat(await s.text());
    check("net: Components asks Download now or Wait for Wi-Fi", /metered/i.test(metered) && /Download now/.test(metered), metered.match(/.{0,80}metered.{0,120}/i)?.[0] || "");
    await s.shot("net-01-metered");
    await page.getByRole("button", { name: /^Download now/ }).first().click({ timeout: 5000 }).catch(() => undefined);
    await sleep(4000);
    const afterAllow = ((await s.invoke("components_list")).value || []).find((r) => r.id === "answers");
    const allowed = (await s.invoke("components_network")).value;
    check("net: Download now lets it start (the dead test proxy then stops it before the internet)", allowed?.metered_allowed === true && afterAllow?.error_kind !== "metered", `${afterAllow?.status} ${afterAllow?.error_kind}; ${JSON.stringify(allowed)}`);
    await s.shot("net-02-allowed");
    await s.invoke("components_cancel", { id: "answers" });
    const part = readdirSync(path.join(run.root, "components", "models")).filter((f) => f.endsWith(".part"));
    check("net: nothing was downloaded", part.every((f) => statSync(path.join(run.root, "components", "models", f)).size === 0), part.join(", ") || "no part files");
    setSeams(run, { net_cost: "unmetered" });
    const unmetered = (await s.invoke("components_network")).value;
    check("net: an unmetered connection does not hold downloads", unmetered?.cost === "unmetered" && unmetered.downloads_wait === false, JSON.stringify(unmetered));
  } catch (err) {
    check("net: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "net");
}

async function phaseRepair() {
  // Hard links to the dev models: removing a link never removes the dev file.
  const run = prepareRun(path.join(OUT, "repair-run"));
  layoutRuntime({ mode: "real", appDir: run.appDir, dataRoot: run.root, components: COMPONENTS });
  const devModels = path.join(COMPONENTS, "models");
  const devState = () => readdirSync(devModels).map((f) => `${f}:${statSync(path.join(devModels, f)).size}:${statSync(path.join(devModels, f)).mtimeMs}`).join("|");
  const before = devState();
  const ctx = await open(run, "repair");
  const { s } = ctx;
  const { page } = s;
  try {
    await s.invoke("settings_set", { onboarded: true, language: "en", offline: true });
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await sleep(4000);
    await installCspWatch(page);
    const linked = readdirSync(path.join(run.root, "components", "models")).filter((f) => f.endsWith(".gguf"));
    const removed = await s.invoke("repair_remove_models");
    const left = readdirSync(path.join(run.root, "components", "models")).filter((f) => f.endsWith(".gguf"));
    check("repair: Remove models deletes the models in this data folder", removed.ok && removed.value?.ok && linked.length > 0 && left.length === 0, `${JSON.stringify(removed.value || removed.error).slice(0, 200)}; ${linked.length} -> ${left.length}`);
    check("repair: the dev models are untouched", devState() === before, "");
    // UX3-06: roles, not the manifest's English names, cross the IPC.
    check("repair: Remove models names the removed roles", JSON.stringify(removed.value?.roles ?? []) === JSON.stringify(["embed", "chat", "rerank"]), JSON.stringify(removed.value?.roles));
    await nav(page, "Help");
    await page.getByRole("button", { name: /Fix a problem|Repair/ }).first().click().catch(() => undefined);
    await sleep(1200);
    await s.shot("repair-01-after-remove");
    const moveRefused = await s.invoke("repair_move_data", { dir: path.join(run.work, "elsewhere") });
    check("repair: Move data refuses a folder named by MSD_DATA_ROOT", moveRefused.value?.kind === "dev_override", JSON.stringify(moveRefused.value || moveRefused.error));
  } catch (err) {
    check("repair: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "repair");
}

async function phaseMove() {
  const key = `Software\\MuteScroll\\DesktopTest-e2e-${Date.now()}`;
  const parentExisted = regKeyExists(PARENT_KEY);
  const run = prepareRun(path.join(OUT, "move-run"), { dataRoot: false, seams: { registry_key: key } });
  const target = path.join(run.work, "moved-data");
  const ctx = await open(run, "move");
  let s = ctx.s;
  let child2 = null;
  try {
    await s.invoke("settings_set", { onboarded: true, language: "en", offline: true });
    await s.invoke("import_files", { paths: [JSON_FIXTURE], names: [JSON_FIXTURE], library: null });
    const oldRoot = run.root;
    check("move: the run uses the profile's default data folder", existsSync(path.join(oldRoot, "catalog.sqlite")), oldRoot);
    const asked = await s.invoke("repair_move_data", { dir: target });
    check("move: Move data asks for a restart", asked.value?.ok && asked.value?.kind === "restarting", JSON.stringify(asked.value || asked.error));
    await s.browser.close().catch(() => undefined);
    // The app restarts itself (a new process, not our child) and moves the data at boot.
    let page = null;
    for (let i = 0; i < 90 && !page; i += 1) {
      await sleep(1000);
      try {
        const pages = await (await fetch(`http://127.0.0.1:${CDP}/json/list`)).json();
        if (pages.some((p) => String(p.url).startsWith("http://tauri.localhost")) && ctx.child.exitCode !== null) page = true;
      } catch {
        // not up yet
      }
    }
    s = await connect(CDP);
    await sleep(4000);
    // The page takes the one-time move notice itself (app_notices), so it is read from the screen.
    const shown = flat(await s.text());
    await s.shot("move-01-notice");
    const told = /Your data is now in|Τα δεδομένα σου βρίσκονται τώρα στο/.test(shown) && shown.includes("moved-data");
    check("move: the data moved at the next start and the app says where", told && existsSync(path.join(target, "catalog.sqlite")) && !existsSync(path.join(oldRoot, "catalog.sqlite")), shown.match(/(Your data is now in|Τα δεδομένα σου βρίσκονται τώρα στο).{0,120}/)?.[0] || shown.slice(0, 200));
    // R1-W3-01: outside %LOCALAPPDATA% the moved folder and its files are private to this user.
    // PowerShell 7: Windows PowerShell started from pwsh cannot load its own Get-Acl module.
    const sddlOf = (p) => (spawnSync("pwsh", ["-NoProfile", "-Command", `(Get-Acl -LiteralPath '${p.replace(/'/g, "''")}').Sddl`], { encoding: "utf8", windowsHide: true }).stdout || "").trim();
    const folderSddl = sddlOf(target);
    const fileSddl = sddlOf(path.join(target, "catalog.sqlite"));
    const priv = (sddl) => /D:P/.test(sddl) && !/;(AU|BU|WD)\)/.test(sddl);
    check("move: the moved data folder and its files are private to this user", priv(folderSddl) && !/;(AU|BU|WD)\)/.test(fileSddl), `${folderSddl.slice(0, 160)} | ${fileSddl.slice(0, 120)}`);
    const reg = spawnSync("reg", ["query", `HKCU\\${key}`, "/v", "DataRoot"], { encoding: "utf8", windowsHide: true }).stdout || "";
    check("move: DataRoot is recorded under the test key only", reg.includes(target) && !regKeyExists(APP_KEY), flat(reg).slice(0, 200));
    const hits = ((await s.invoke("search_query", { query: "pricing fee" })).value?.results || []).length;
    check("move: search works from the new folder", hits > 0, `${hits} hits`);
    await s.invoke("settings_set", { language: "en" });
    await s.page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await s.page.reload();
    await sleep(3000);
    await s.shot("move-02-search-ready");
    child2 = true;
  } catch (err) {
    check("move: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, { s, child: child2 ? null : ctx.child }, "move");
  spawnSync("reg", ["delete", `HKCU\\${key}`, "/f"], { windowsHide: true });
  // Writing the test key created HKCU\Software\MuteScroll when it was missing: remove it again
  // when nothing else is in it (R1-W3-06). The real Desktop key would keep it.
  if (!parentExisted && regKeyEmpty(PARENT_KEY)) spawnSync("reg", ["delete", `HKCU\\${PARENT_KEY}`, "/f"], { windowsHide: true });
  check("move: the test registry key is deleted", !regKeyExists(key), key);
  check("move: no empty Software\\MuteScroll is left behind", parentExisted || !regKeyExists(PARENT_KEY), PARENT_KEY);
}

async function phaseWebView2() {
  const run = prepareRun(path.join(OUT, "webview2-run"), { seams: { webview2_version: "110.0.1587.41" } });
  const ctx = await open(run, "webview2");
  const { s } = ctx;
  const { page } = s;
  try {
    await s.invoke("settings_set", { onboarded: true, language: "en", offline: true });
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await sleep(4000);
    await installCspWatch(page);
    const report = (await s.invoke("app_self_test")).value;
    const web = (report?.checks || []).find((c) => c.id === "webview2");
    check("webview2: the start self-test reports an old WebView2 (seam)", web && web.ok === false && web.kind === "webview2_old" && web.detail === "110.0.1587.41", JSON.stringify(web));
    const runtime = (report?.checks || []).find((c) => c.id === "runtime");
    note(`webview2: start self-test ${report?.elapsed_ms} ms, checks ${(report?.checks || []).map((c) => `${c.id}:${c.ok ? "ok" : c.kind}`).join(" ")}, runtime ${JSON.stringify(runtime)}`);
    const text = flat(await s.text());
    check("webview2: the app shows the WebView2 notice", /WebView2/.test(text), text.match(/.{0,60}WebView2.{0,120}/)?.[0] || "");
    await s.shot("webview2-01-banner");
    // The native warning dialog is outside the page: tools/dialog-shot.ps1 brings it above other
    // windows, photographs that window only and reads its texts (UX3-18).
    const en = dialogShot(ctx.child.pid, path.join(SHOTS, "webview2-02-native-dialog-en.png"));
    check("webview2: the native dialog reads 'A newer WebView2 is needed' in English", en.title === "A newer WebView2 is needed" && en.texts.some((t) => /WebView2 Runtime 125 or newer\. This PC has version 110\.0\.1587\.41/.test(t)), JSON.stringify(en).slice(0, 300));
    await s.invoke("settings_set", { language: "el" });
  } catch (err) {
    check("webview2: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "webview2");
  // The same dialog in Greek: the language is read at start.
  const ctxEl = await open(run, "webview2-el");
  try {
    const el = dialogShot(ctxEl.child.pid, path.join(SHOTS, "webview2-03-native-dialog-el.png"));
    check("webview2: the native dialog is in Greek in the Greek UI", el.title === "Χρειάζεται νεότερο WebView2" && el.texts.some((t) => /WebView2 Runtime 125 ή νεότερο/.test(t)), JSON.stringify(el).slice(0, 300));
  } catch (err) {
    check("webview2: the Greek start ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctxEl, "webview2-el");
}

/** The app's native message dialog: its picture (that window only) and its texts. */
function dialogShot(pid, out) {
  const res = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(E2E_DIR, "tools", "dialog-shot.ps1"), "-AppPid", String(pid), "-Out", out], { encoding: "utf8", windowsHide: true, timeout: 60000 });
  note(`dialog-shot: ${flat(res.stdout || "")} ${flat(res.stderr || "").slice(0, 200)}`);
  try {
    return { texts: [], ...JSON.parse((res.stdout || "").trim().split(/\r?\n/).pop() || "{}") };
  } catch {
    return { found: false, texts: [] };
  }
}

async function phaseUpdater() {
  if (!UPDATER_APP) {
    note("updater: skipped (no --updater-app)");
    return;
  }
  const feed = path.join(OUT, "update-feed");
  const manifestSeams = JSON.parse(readFileSync(path.join(feed, "seams-manifest.json"), "utf8"));
  const server = spawn(process.execPath, [path.join(E2E_DIR, "update-feed.mjs"), "serve", "--dir", feed, "--port", FEED_PORT], { stdio: ["ignore", "pipe", "inherit"], windowsHide: true });
  await new Promise((resolve) => server.stdout.once("data", resolve));
  const scenario = async (kind, name) => (await fetch(`http://127.0.0.1:${FEED_PORT}/scenario/${kind}/${name}`)).json();
  const run = prepareRun(path.join(OUT, "updater-run"), { exe: UPDATER_APP, seams: manifestSeams });
  const ctx = await open(run, "updater");
  const { s } = ctx;
  const { page } = s;
  try {
    await s.invoke("settings_set", { onboarded: true, language: "en", offline: false, update_checks: true });
    await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
    await page.reload();
    await sleep(4000);
    await installCspWatch(page);
    await listen(page);
    const first = (await s.invoke("update_status")).value;
    check("updater: the test build has the updater on", first && first.off_reason == null, JSON.stringify(first));
    await scenario("latest", "rollout0");
    await scenario("manifest", "plain");
    const notYet = (await within(s.invoke("update_check"), 180000, "update_check")).value;
    check("updater: rollout 0 % leaves this install for later", notYet?.state === "not_yet", `${notYet?.state} ${notYet?.error_kind ?? ""}`);
    await scenario("latest", "badsig");
    const bad = (await within(s.invoke("update_check"), 180000, "update_check")).value;
    check("updater: a download whose signature does not match is refused", bad?.state === "error" && bad.error_kind === "signature", `${bad?.state} ${bad?.error_kind}`);
    await scenario("latest", "otherversion");
    const other = (await within(s.invoke("update_check"), 180000, "update_check")).value;
    check("updater: an installer signed for another version is refused", other?.state === "error" && other.error_kind === "signature", `${other?.state} ${other?.error_kind}`);
    await scenario("latest", "rollout100");
    const ready = (await within(s.invoke("update_check"), 180000, "update_check")).value;
    const updates = path.join(run.root, "updates");
    const files = existsSync(updates) ? readdirSync(updates) : [];
    check("updater: rollout 100 % downloads and verifies the update", ready?.state === "ready" && ready.version === "9.9.9" && files.some((f) => f.includes("9.9.9")), `${ready?.state} ${ready?.version}; ${files.join(", ")}`);
    await page.reload();
    await sleep(3000);
    await installCspWatch(page);
    const bannerReady = flat(await s.text());
    check("updater: the banner says the version is ready and installs on close", bannerReady.includes("Version 9.9.9 is ready"), bannerReady.match(/Version 9\.9\.9.{0,120}/)?.[0] || bannerReady.slice(0, 160));
    await s.shot("updater-01-ready");
    await scenario("manifest", "blocked");
    const blocked = (await within(s.invoke("update_check"), 180000, "update_check")).value;
    check("updater: a signed manifest that blocks this version marks it blocked", blocked?.blocked === true, JSON.stringify(blocked).slice(0, 200));
    await page.reload();
    await sleep(3000);
    await installCspWatch(page);
    const bannerBlocked = flat(await s.text());
    check("updater: the blocked-version banner shows", bannerBlocked.includes("This version has a known problem"), bannerBlocked.slice(0, 200));
    // R1-W3-03: "Install now" whose installer cannot start (the feed's file is not a program)
    // fails before anything stops: the update stays ready, no handover marker is left, and the
    // assistant pipe still serves.
    const installed = (await within(s.invoke("update_install"), 120000, "update_install")).value;
    check("updater: Install now that cannot start the installer keeps the update ready", installed?.state === "ready" && installed?.error_kind === "other", `${installed?.state} ${installed?.error_kind}`);
    check("updater: no handover marker is left after the failed install", !existsSync(path.join(run.root, "state", "update-installing")), "");
    await s.invoke("assistants_set_allowed", { allowed: true });
    const after = await mcpFlow({
      bridge: path.join(run.appDir, "mutescroll-desktop-mcp.exe"),
      env: { ...run.env, MSD_APP_EXE: run.app },
      client: "Wave3 Updater Client",
      query: "pricing fee",
      onAsk: async (client) => {
        await s.invoke("assistants_decide_client", { client, allow: true });
      },
      log: () => undefined,
    });
    check("updater: the assistant pipe still answers after the failed install", after.initialize?.serverInfo?.name === "mutescroll-library", JSON.stringify(after.initialize || after.error || {}).slice(0, 160));
    await s.shot("updater-02-blocked");
    const requests = readFileSync(path.join(feed, "requests.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
    const uas = [...new Set(requests.filter((r) => !r.path.startsWith("/scenario/")).map((r) => r.ua))];
    check("updater: requests carry only the version-only user agent", requests.length > 0 && uas.every((u) => /^MuteScrollDesktop\/\d+\.\d+\.\d+$/.test(u) || u.startsWith("tauri-updater")), uas.join(" | "));
    note(`updater: feed requests ${requests.map((r) => r.path).join(" ")}`);
  } catch (err) {
    check("updater: ran to the end", false, err.stack || err.message);
  }
  await closeRun(run, ctx, "updater");
  server.kill();
  const installers = processes(["MuteScrollDesktop_9.9.9_x64-setup.exe"]);
  check("updater: --quit-running never starts the downloaded installer", installers.length === 0, "");
}

// ---------------------------------------------------------------------------------------- run

if (!existsSync(APP)) throw new Error(`--app not found: ${APP}`);
if (processes(["MuteScrollDesktop.exe"]).length) throw new Error("another MuteScroll Desktop is running");
mkdirSync(SHOTS, { recursive: true });
const realBefore = realConfigState();
const keyBefore = regKeyExists(APP_KEY);
const startProcesses = processes();
const phases = { core: phaseCore, stopload: phaseStopLoad, integrity: phaseIntegrity, net: phaseNet, repair: phaseRepair, move: phaseMove, webview2: phaseWebView2, updater: phaseUpdater };
for (const name of PHASES) {
  console.log(`=== ${name}`);
  try {
    await phases[name]();
  } catch (err) {
    check(`${name}: phase started`, false, err.stack || err.message);
  }
}
const realAfter = realConfigState();
check("real assistant configs are unchanged", JSON.stringify(realAfter) === JSON.stringify(realBefore), realAfter.filter((x, i) => x !== realBefore[i]).join("; "));
check("HKCU\\Software\\MuteScroll\\Desktop was not created", keyBefore || !regKeyExists(APP_KEY), "");
const left = newProcesses(startProcesses);
check("nothing of ours is left running", left.length === 0, left.map((p) => `${p.image} ${p.pid}`).join(", "));
writeFileSync(path.join(OUT, "report-wave3.json"), JSON.stringify({ app: APP, updaterApp: UPDATER_APP, phases: PHASES, at: new Date().toISOString(), realBefore, realAfter, results }, null, 1));
const failed = results.filter((r) => !r.ok);
console.log(failed.length ? `wave3: ${failed.length} check(s) failed` : `wave3: ok, ${results.filter((r) => !r.note).length} checks`);
process.exit(failed.length ? 1 : 0);
