#!/usr/bin/env node
// Desktop MCP conformance through the real bridge (R3-M7, R3-m4). No app, library or model:
// the test pipe server (tests/mcp-conformance/pipe-server) serves msd-mcp's DesktopServer over
// FakeBackend::sample() on a test pipe, and the real mutescroll-desktop-mcp.exe connects to it.
//
//   node tests/mcp-conformance/conformance.mjs --bridge <mutescroll-desktop-mcp.exe> --server <msd-test-pipe-server.exe> [--clients 10]
//
// Checks, per protocol version 2025-03-26, 2025-06-18 and 2025-11-25:
//   initialize echoes the version and names the server (mutescroll-library, "MuteScroll Desktop");
//   tools/list equals the pinned desktop tools hash (crates/msd-mcp/tests/tools_hash.rs) and the
//   tool names of mcpb/manifest.json; search and fetch answer with structured content;
//   an unknown tool and a bad argument come back as errors, not crashes; stdout is JSON only.
// Then: an unsupported protocol version gets one of ours; N bridges (default 10) at once each
// initialize, list and search; and a bridge spawned from Node's child_process (the way Electron
// and Node assistants start servers) exits 0 when its stdin closes.
// Exit code 1 when a check fails.
import path from "node:path";
import { bridgeEnv, contentText, openBridge, pinnedToolsHash, startPipeServer, toolNames, toolsHash, uniquePipe } from "./lib.mjs";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const bridgeExe = path.resolve(arg("bridge", process.env.MSD_BRIDGE_EXE ?? ""));
const serverExe = path.resolve(arg("server", process.env.MSD_PIPE_SERVER_EXE ?? ""));
const clients = Number(arg("clients", "10"));
const VERSIONS = ["2025-03-26", "2025-06-18", "2025-11-25"];

let failed = 0;
function check(name, ok, detail = "") {
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` (${detail})` : ""}`);
  if (!ok) failed += 1;
}

const pinned = pinnedToolsHash();
const names = toolNames();
const pipe = uniquePipe("main");
const server = await startPipeServer(serverExe, pipe);
const env = bridgeEnv(pipe, serverExe);

try {
  for (const version of VERSIONS) {
    const s = openBridge(bridgeExe, env);
    try {
      const init = await s.initialize(version, `conformance-${version}`);
      check(`${version} initialize echoes the version`, init.result?.protocolVersion === version, init.result?.protocolVersion ?? JSON.stringify(init.error));
      check(`${version} server name and title`, init.result?.serverInfo?.name === "mutescroll-library" && init.result?.serverInfo?.title === "MuteScroll Desktop", JSON.stringify(init.result?.serverInfo));
      check(`${version} advertises tools`, Boolean(init.result?.capabilities?.tools));

      const list = await s.request("tools/list", {});
      const tools = list.result?.tools ?? [];
      const hash = toolsHash(tools);
      check(`${version} tools/list matches the pinned desktop tools hash`, hash === pinned, hash);
      check(`${version} tool names match mcpb/manifest.json`, JSON.stringify(tools.map((t) => t.name)) === JSON.stringify(names), tools.map((t) => t.name).join(","));

      const search = await s.request("tools/call", { name: "search", arguments: { query: "pricing" } });
      const results = search.result?.structuredContent?.results ?? [];
      check(`${version} search answers`, search.result?.isError === false && results.length > 0, `${results.length} results`);
      check(`${version} search result carries id, timestamp and url`, results[0]?.id === "c-pricing-1" && results[0]?.timestamp === "00:01:00" && /^mutescroll-desktop:\/\/open\?/.test(results[0]?.url ?? ""), JSON.stringify(results[0] ?? {}).slice(0, 160));
      check(`${version} search text names the result id`, contentText(search.result).includes("c-pricing-1"));

      const fetch = await s.request("tools/call", { name: "fetch", arguments: { id: results[0]?.id ?? "c-pricing-1" } });
      const doc = fetch.result?.structuredContent;
      check(`${version} fetch answers`, fetch.result?.isError === false && doc?.id === "c-pricing-1" && typeof doc?.text === "string" && doc.text.length > 0, JSON.stringify(doc ?? fetch.error ?? {}).slice(0, 160));

      const unknown = await s.request("tools/call", { name: "no_such_tool", arguments: {} });
      check(`${version} an unknown tool is an error`, Boolean(unknown.error) || unknown.result?.isError === true);
      const bad = await s.request("tools/call", { name: "search", arguments: { query: 42 } });
      check(`${version} a bad argument is an error`, Boolean(bad.error) || bad.result?.isError === true);
      check(`${version} stdout carries only JSON-RPC`, s.nonJson.length === 0, s.nonJson.slice(0, 2).join(" | "));
    } catch (err) {
      check(`${version} session`, false, err.message);
    } finally {
      check(`${version} bridge exits 0 when stdin closes`, (await s.close()) === 0);
    }
  }

  {
    const s = openBridge(bridgeExe, env);
    const init = await s.initialize("2099-01-01", "conformance-future");
    const got = init.result?.protocolVersion;
    check("an unsupported protocol version gets a supported one", VERSIONS.includes(got), got ?? JSON.stringify(init.error));
    await s.close();
  }

  {
    const started = Date.now();
    const runs = await Promise.allSettled(
      Array.from({ length: clients }, async (_, i) => {
        const s = openBridge(bridgeExe, env);
        try {
          const init = await s.initialize("2025-06-18", `conformance-client-${i}`);
          if (init.result?.protocolVersion !== "2025-06-18") throw new Error(`client ${i}: initialize ${JSON.stringify(init.error ?? init.result)}`);
          const list = await s.request("tools/list", {});
          if (toolsHash(list.result?.tools ?? []) !== pinned) throw new Error(`client ${i}: tools hash`);
          const search = await s.request("tools/call", { name: "search", arguments: { query: "pricing" } });
          if (search.result?.isError !== false) throw new Error(`client ${i}: search ${JSON.stringify(search).slice(0, 200)}`);
          return i;
        } finally {
          await s.close();
        }
      }),
    );
    const bad = runs.filter((r) => r.status === "rejected").map((r) => r.reason.message);
    check(`${clients} concurrent clients through ${clients} bridges`, bad.length === 0, bad.length ? bad.join("; ") : `${((Date.now() - started) / 1000).toFixed(1)} s`);
  }
} finally {
  const code = await server.stop();
  check("pipe server stops cleanly", code === 0, `exit ${code}`);
  const log = server.log();
  check("the server log carries no query text", !/pricing/i.test(log), log.split("\n").filter(Boolean).slice(-2).join(" | "));
}

console.log(failed ? `conformance: ${failed} check(s) failed` : "conformance: ok");
process.exit(failed ? 1 : 0);
