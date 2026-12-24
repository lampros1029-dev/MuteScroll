// Shared helpers for the desktop MCP conformance scripts: the test pipe server, a JSON-RPC client
// over the bridge's stdio, the pinned tools hash and serde-compatible canonical JSON.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const DESKTOP = path.resolve(here, "../..");

/** PINNED_TOOLS_SHA256 from crates/msd-mcp/tests/tools_hash.rs (the operator-pinned hash). */
export function pinnedToolsHash() {
  const src = readFileSync(path.join(DESKTOP, "crates/msd-mcp/tests/tools_hash.rs"), "utf8");
  const m = /PINNED_TOOLS_SHA256:\s*&str\s*=\s*"([0-9a-f]{64})"/.exec(src);
  if (!m) throw new Error("PINNED_TOOLS_SHA256 not found in tools_hash.rs");
  return m[1];
}

/** Tool names in the Claude Desktop bundle manifest (the tools_hash test pins them to TOOL_NAMES). */
export function toolNames() {
  return JSON.parse(readFileSync(path.join(DESKTOP, "mcpb/manifest.json"), "utf8")).tools.map((t) => t.name);
}

/** msd_mcp::canonical_json: object keys sorted at every level, no whitespace. */
export function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`)
      .join(",")}}`;
  }
  return JSON.stringify(value);
}

export function toolsHash(tools) {
  return createHash("sha256").update(canonicalJson(tools), "utf8").digest("hex");
}

export function uniquePipe(tag) {
  return `\\\\.\\pipe\\mutescroll-library-conformance-${tag}-${process.pid}-${Date.now()}`;
}

/** Starts the test pipe server; resolves once it printed READY. */
export function startPipeServer(exe, pipe) {
  return new Promise((resolve, reject) => {
    const child = spawn(exe, [pipe], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    let out = "";
    let err = "";
    const timer = setTimeout(() => reject(new Error(`pipe server not ready in 20 s: ${err}`)), 20000);
    child.stderr.on("data", (d) => (err += d.toString()));
    child.stdout.on("data", (d) => {
      out += d.toString();
      if (out.includes("READY")) {
        clearTimeout(timer);
        resolve({
          child,
          log: () => err,
          stop: () =>
            new Promise((done) => {
              if (child.exitCode !== null) return done(child.exitCode);
              child.once("exit", (code) => done(code));
              child.stdin.end();
              setTimeout(() => child.kill(), 5000);
            }),
        });
      }
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`pipe server exited with ${code}: ${err}`));
    });
  });
}

/** The environment the bridge needs to reach a test pipe server instead of the app. */
export function bridgeEnv(pipe, serverExe) {
  return {
    MSD_PIPE_NAME: pipe,
    MSD_BRIDGE_NO_LAUNCH: "1",
    MSD_BRIDGE_STARTUP_MS: "5000",
    MSD_BRIDGE_RECONNECT_MS: "5000",
    // The pipe server's image path is what the bridge accepts as the app (signed builds check it).
    MSD_APP_EXE: serverExe,
  };
}

/** A JSON-RPC session over the bridge's stdio (one JSON message per line). */
export function openBridge(bridgeExe, env, args = ["stdio", "--managed-by=mutescroll-desktop"]) {
  const child = spawn(bridgeExe, args, { env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  let buffer = "";
  let stderr = "";
  const waiting = new Map();
  const notifications = [];
  const nonJson = [];
  child.stderr.on("data", (d) => (stderr += d.toString()));
  child.stdout.on("data", (d) => {
    buffer += d.toString();
    let i;
    while ((i = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, i).trim();
      buffer = buffer.slice(i + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        nonJson.push(line);
        continue;
      }
      if (msg.id !== undefined && waiting.has(msg.id)) {
        waiting.get(msg.id)(msg);
        waiting.delete(msg.id);
      } else notifications.push(msg);
    }
  });
  let next = 1;
  const session = {
    child,
    notifications,
    nonJson,
    stderr: () => stderr,
    send(msg) {
      child.stdin.write(`${JSON.stringify(msg)}\n`);
    },
    request(method, params, timeoutMs = 20000) {
      const id = next++;
      session.send({ jsonrpc: "2.0", id, method, params });
      return new Promise((resolve, reject) => {
        const t = setTimeout(() => {
          waiting.delete(id);
          reject(new Error(`${method} timed out after ${timeoutMs} ms; bridge stderr: ${stderr.slice(-400)}`));
        }, timeoutMs);
        waiting.set(id, (m) => {
          clearTimeout(t);
          resolve(m);
        });
      });
    },
    async initialize(protocolVersion, clientName = "conformance-client") {
      const res = await session.request("initialize", { protocolVersion, capabilities: {}, clientInfo: { name: clientName, version: "1.0.0" } });
      session.send({ jsonrpc: "2.0", method: "notifications/initialized" });
      return res;
    },
    close() {
      return new Promise((resolve) => {
        if (child.exitCode !== null) return resolve(child.exitCode);
        const t = setTimeout(() => child.kill(), 5000);
        child.once("exit", (code) => {
          clearTimeout(t);
          resolve(code);
        });
        child.stdin.end();
      });
    },
  };
  return session;
}

export function contentText(result) {
  return (result?.content ?? []).map((c) => c.text ?? "").join("\n");
}
