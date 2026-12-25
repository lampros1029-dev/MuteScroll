#!/usr/bin/env node
// MCP Inspector CLI through the real bridge (ULTRAPLAN 9.1 MCP conformance row, amendment 8).
// CI only (.github/workflows/desktop-mcp.yml): the Inspector is never installed on a dev PC.
//
//   node tests/mcp-conformance/inspector.mjs --bridge <mutescroll-desktop-mcp.exe> --server <msd-test-pipe-server.exe>
//        [--inspector-js <node_modules/@modelcontextprotocol/inspector/clients/launcher/build/index.js>]
//        [--inspector @modelcontextprotocol/inspector@2.20.0] [--eras legacy,modern] [--dry-run]
// With --inspector-js (CI installs the pinned version into a temp prefix) the launcher runs under
// this Node without a shell; otherwise through `npx --yes <package>`.
//
// For each protocol era it runs the Inspector CLI (`--cli --format json`) four times against
// `<bridge> stdio`: tools/list (the six desktop tools, and the pinned hash when the Inspector
// passes the tools through unchanged), tools/call search, tools/call fetch, and an unknown tool
// (must fail). The bridge reaches the test pipe server through -e variables, because the
// Inspector starts stdio servers with a minimal environment.
// Exit code 1 when a check fails.
import { spawn } from "node:child_process";
import path from "node:path";
import { bridgeEnv, pinnedToolsHash, startPipeServer, toolNames, toolsHash, uniquePipe } from "./lib.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const dryRun = process.argv.includes("--dry-run");
const bridgeExe = path.resolve(arg("bridge", process.env.MSD_BRIDGE_EXE ?? ""));
const serverExe = path.resolve(arg("server", process.env.MSD_PIPE_SERVER_EXE ?? ""));
const inspector = arg("inspector", "@modelcontextprotocol/inspector@2.20.0");
const inspectorJs = arg("inspector-js") ? path.resolve(arg("inspector-js")) : null;
const eras = arg("eras", "legacy,modern").split(",");

let failed = 0;
function check(name, ok, detail = "") {
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` (${detail})` : ""}`);
  if (!ok) failed += 1;
}

/** Inspector argv for one call; the server command goes after `--`. */
export function inspectorArgs({ era, env, method, tool, toolArgs = {} }) {
  const args = ["--cli", "--format", "json", "--protocol-era", era, "--connect-timeout", "20000"];
  for (const [k, v] of Object.entries(env)) args.push("-e", `${k}=${v}`);
  args.push("--method", method);
  if (tool) args.push("--tool-name", tool);
  for (const [k, v] of Object.entries(toolArgs)) args.push("--tool-arg", `${k}=${v}`);
  args.push("--", bridgeExe, "stdio", "--managed-by=mutescroll-desktop");
  return args;
}

function run(args) {
  return new Promise((resolve) => {
    let child;
    if (inspectorJs) {
      child = spawn(process.execPath, [inspectorJs, ...args], { windowsHide: true });
    } else {
      // npx is a .cmd on Windows; a shell is needed to start it, so every argument is quoted.
      const quoted = ["--yes", inspector, ...args].map((a) => (/[\s"&|<>^]/.test(a) ? `"${a.replace(/"/g, '\\"')}"` : a));
      child = spawn(process.platform === "win32" ? "npx.cmd" : "npx", quoted, { shell: true, windowsHide: true });
    }
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (d) => (stdout += d.toString()));
    child.stderr.on("data", (d) => (stderr += d.toString()));
    const timer = setTimeout(() => child.kill(), 180000);
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({ code, stdout, stderr });
    });
  });
}

/** The first JSON value in the Inspector's stdout (`--format json` prints one object). */
function parseJson(stdout) {
  const start = stdout.search(/[{[]/);
  if (start < 0) return null;
  try {
    return JSON.parse(stdout.slice(start));
  } catch {
    for (const line of stdout.split(/\r?\n/)) {
      try {
        return JSON.parse(line);
      } catch {
        // keep looking
      }
    }
    return null;
  }
}

/** Finds the first value under `key` anywhere in `value`. */
function find(value, key) {
  if (!value || typeof value !== "object") return undefined;
  if (key in value) return value[key];
  for (const v of Object.values(value)) {
    const hit = find(v, key);
    if (hit !== undefined) return hit;
  }
  return undefined;
}

const pinned = pinnedToolsHash();
const names = toolNames();
const pipe = uniquePipe("inspector");
const env = bridgeEnv(pipe, serverExe);

if (dryRun) {
  const launcher = inspectorJs ? `node ${inspectorJs}` : `npx --yes ${inspector}`;
  for (const era of eras) console.log(`${launcher} ${inspectorArgs({ era, env, method: "tools/list" }).join(" ")}`);
  process.exit(0);
}

const server = await startPipeServer(serverExe, pipe);
try {
  for (const era of eras) {
    const list = await run(inspectorArgs({ era, env, method: "tools/list" }));
    const listed = parseJson(list.stdout);
    const tools = find(listed, "tools") ?? [];
    check(`${era}: Inspector tools/list exits 0`, list.code === 0, list.code === 0 ? "" : `${list.code}: ${list.stderr.slice(-400)}`);
    check(`${era}: Inspector lists the six desktop tools`, JSON.stringify(tools.map?.((t) => t.name) ?? []) === JSON.stringify(names), JSON.stringify(tools.map?.((t) => t.name) ?? listed).slice(0, 200));
    const hash = Array.isArray(tools) ? toolsHash(tools) : "";
    // The raw hash is enforced by conformance.mjs; through the Inspector it is reported, since a
    // client may normalise fields it parses.
    console.log(`${hash === pinned ? "PASS" : "NOTE"} ${era}: tools hash through the Inspector ${hash === pinned ? "matches the pin" : `is ${hash}`}`);

    const search = await run(inspectorArgs({ era, env, method: "tools/call", tool: "search", toolArgs: { query: "pricing" } }));
    const sr = parseJson(search.stdout);
    check(`${era}: Inspector search`, search.code === 0 && find(sr, "isError") !== true && JSON.stringify(sr ?? {}).includes("c-pricing-1"), search.code === 0 ? "" : `${search.code}: ${search.stderr.slice(-400)}`);

    const fetch = await run(inspectorArgs({ era, env, method: "tools/call", tool: "fetch", toolArgs: { id: "c-pricing-1" } }));
    const fr = parseJson(fetch.stdout);
    check(`${era}: Inspector fetch`, fetch.code === 0 && find(fr, "isError") !== true && JSON.stringify(fr ?? {}).includes("Pricing call"), fetch.code === 0 ? "" : `${fetch.code}: ${fetch.stderr.slice(-400)}`);

    const unknown = await run(inspectorArgs({ era, env, method: "tools/call", tool: "no_such_tool" }));
    const ur = parseJson(unknown.stdout);
    check(`${era}: Inspector reports an unknown tool as an error`, unknown.code !== 0 || find(ur, "isError") === true);
  }
} finally {
  await server.stop();
}
console.log(failed ? `inspector: ${failed} check(s) failed` : "inspector: ok");
process.exit(failed ? 1 : 0);
