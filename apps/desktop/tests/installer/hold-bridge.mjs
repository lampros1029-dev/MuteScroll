#!/usr/bin/env node
// An assistant that keeps the bridge open across an upgrade (tests/installer/upgrade-locked.ps1).
// Starts <bridge> stdio, initializes once, then calls tools/list every 2 s on the same session and
// appends one JSON line per call to <log>: { t, ok, ms, error }. Stops when <stop file> exists,
// then closes stdin and writes a final { done, exit } line. The environment (fake profile,
// MSD_DATA_ROOT) comes from the caller.
//   node tests/installer/hold-bridge.mjs <bridge.exe> <log.jsonl> <stop file>
import { appendFileSync, existsSync } from "node:fs";
import { openMcp } from "../e2e-native/mcp-client.mjs";

const [bridge, log, stop] = process.argv.slice(2);
if (!bridge || !log || !stop) {
  console.error("usage: hold-bridge.mjs <bridge.exe> <log.jsonl> <stop file>");
  process.exit(2);
}
const write = (row) => appendFileSync(log, `${JSON.stringify({ t: new Date().toISOString(), ...row })}\n`);
const s = openMcp(bridge, {});
write({ started: true, pid: s.child.pid });
try {
  const init = await s.rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "Upgrade Test Client", version: "1.0.0" } }, 90000);
  write({ initialize: init.result?.protocolVersion ?? null, error: init.error?.message ?? null });
  s.notify("notifications/initialized");
} catch (err) {
  write({ initialize: null, error: err.message });
}
while (!existsSync(stop)) {
  const t0 = Date.now();
  try {
    const list = await s.rpc("tools/list", {}, 30000);
    const n = list.result?.tools?.length ?? 0;
    write({ ok: n === 6, tools: n, ms: Date.now() - t0, error: list.error?.message ?? null });
  } catch (err) {
    write({ ok: false, ms: Date.now() - t0, error: err.message });
  }
  await new Promise((r) => setTimeout(r, 2000));
}
const exit = await s.close();
write({ done: true, exit, stderr: s.stderr().slice(-500) });
process.exit(0);
