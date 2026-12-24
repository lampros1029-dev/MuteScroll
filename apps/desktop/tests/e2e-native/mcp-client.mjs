// A minimal MCP stdio client over the real bridge (mutescroll-desktop-mcp.exe) talking to the
// running app: initialize, tools/list, search (the first search asks the person in the app;
// `onAsk` answers it, then the search is retried), fetch and, optionally, ask.
//
//   node tests/e2e-native/mcp-client.mjs --bridge <exe> --app <MuteScrollDesktop.exe> --work <dir> [--client "E2E Test Client"] [--ask] [--once]
//
// --work is the run folder made by run.mjs (profile and data root inside it), so the bridge sees
// the same fake profile as the app. Without --ask the slow answer step is skipped.
import { spawn } from "node:child_process";
import { appendFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { LOGS } from "./lib.mjs";

const text = (res) => (res?.result?.content || []).map((c) => c.text).join("\n");

/** Opens a session. `env` must carry the fake profile and MSD_DATA_ROOT (and MSD_APP_EXE). */
export function openMcp(bridge, env) {
  const child = spawn(bridge, ["stdio", "--managed-by=mutescroll-desktop"], { env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  let buf = "";
  let stderr = "";
  const waiters = new Map();
  const nonJson = [];
  child.stderr.on("data", (d) => (stderr += d.toString()));
  child.stdout.on("data", (d) => {
    buf += d.toString();
    let i;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i).trim();
      buf = buf.slice(i + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        nonJson.push(line);
        continue;
      }
      if (msg.id != null && waiters.has(msg.id)) {
        waiters.get(msg.id)(msg);
        waiters.delete(msg.id);
      }
    }
  });
  let next = 1;
  const rpc = (method, params, timeoutMs = 200000) => {
    const id = next++;
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => reject(new Error(`${method} timed out; bridge stderr: ${stderr.slice(-300)}`)), timeoutMs);
      waiters.set(id, (m) => {
        clearTimeout(t);
        resolve(m);
      });
    });
  };
  return {
    child,
    rpc,
    nonJson,
    stderr: () => stderr,
    notify: (method) => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method }) + "\n"),
    close: () =>
      new Promise((resolve) => {
        if (child.exitCode !== null) return resolve(child.exitCode);
        const t = setTimeout(() => child.kill(), 5000);
        child.once("exit", (code) => {
          clearTimeout(t);
          resolve(code);
        });
        child.stdin.end();
      }),
  };
}

/**
 * The whole client flow. `onAsk(clientName)` is called once when the app asks the person about
 * this client (the run answers it in the app's dialog). Returns a report object.
 */
export async function mcpFlow({ bridge, env, client = "E2E Test Client", query = "pricing fee", ask = false, onAsk = null, approveMs = 120000, log = () => {} }) {
  const s = openMcp(bridge, env);
  const report = { client };
  try {
    const t0 = Date.now();
    const init = await s.rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: client, version: "1.0.0" } }, 60000);
    report.initialize = { protocolVersion: init.result?.protocolVersion, serverInfo: init.result?.serverInfo, ms: Date.now() - t0, error: init.error?.message };
    s.notify("notifications/initialized");
    const list = await s.rpc("tools/list", {});
    report.tools = (list.result?.tools || []).map((t) => t.name);
    report.toolsRaw = list.result?.tools || [];
    let search;
    const until = Date.now() + approveMs;
    for (;;) {
      search = await s.rpc("tools/call", { name: "search", arguments: { query } });
      const body = text(search);
      if (search.result?.isError || /is asking whether/.test(body)) {
        if (!report.askedFirst) {
          report.askedFirst = body.slice(0, 300);
          log(`search refused first: ${body.slice(0, 200)}`);
          if (onAsk) await onAsk(client);
        }
        if (Date.now() > until) {
          report.gaveUp = true;
          break;
        }
        await new Promise((r) => setTimeout(r, 2000));
        continue;
      }
      break;
    }
    const results = search.result?.structuredContent?.results || [];
    report.search = { isError: search.result?.isError, count: results.length, first: results[0] ? { id: results[0].id, title: results[0].title, timestamp: results[0].timestamp } : null };
    if (results[0]?.id) {
      const f = await s.rpc("tools/call", { name: "fetch", arguments: { id: results[0].id } });
      const doc = f.result?.structuredContent;
      report.fetch = doc ? { id: doc.id, title: doc.title, url: doc.url, len: doc.text?.length, isError: f.result?.isError } : { error: text(f).slice(0, 300) };
    }
    if (ask) {
      const ta = Date.now();
      const a = await s.rpc("tools/call", { name: "ask", arguments: { question: "What is the fee they talk about?" } }, 300000);
      report.ask = { ms: Date.now() - ta, isError: a.result?.isError, text: text(a).slice(0, 600) };
    }
    report.nonJson = s.nonJson.slice(0, 3);
  } finally {
    report.exitCode = await s.close();
  }
  return report;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const arg = (name, fallback) => {
    const i = process.argv.indexOf(`--${name}`);
    return i > 0 ? process.argv[i + 1] : fallback;
  };
  const work = path.resolve(arg("work", ""));
  const profile = path.join(work, "profile");
  const env = {
    MSD_DATA_ROOT: path.join(work, "root"),
    USERPROFILE: profile,
    HOME: profile,
    APPDATA: path.join(profile, "AppData", "Roaming"),
    LOCALAPPDATA: path.join(profile, "AppData", "Local"),
    CLAUDE_CONFIG_DIR: path.join(profile, ".claude"),
    CODEX_HOME: path.join(profile, ".codex"),
    MSD_APP_EXE: path.resolve(arg("app", "")),
  };
  const logLine = (line) => {
    console.log(line);
    appendFileSync(path.join(LOGS, "mcp-client.log"), `${line}\n`);
  };
  const report = await mcpFlow({ bridge: path.resolve(arg("bridge", "")), env, client: arg("client", "E2E Test Client"), ask: process.argv.includes("--ask"), approveMs: process.argv.includes("--once") ? 0 : 240000, log: logLine });
  delete report.toolsRaw;
  logLine(JSON.stringify(report, null, 1));
}
