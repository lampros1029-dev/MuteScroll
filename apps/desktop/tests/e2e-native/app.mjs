// Starts and stops the real app with a fake profile and the WebView2 debugging port.
import { spawn, spawnSync } from "node:child_process";
import { openSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { LOGS } from "./lib.mjs";

/** Image names of the processes a run may leave behind. */
export const OUR_IMAGES = ["MuteScrollDesktop.exe", "mutescroll-desktop-mcp.exe", "llama-server.exe", "msd-fake-llama-server.exe"];

/** { image, pid } of running processes with these image names (tasklist, read only). */
export function processes(images = OUR_IMAGES) {
  const res = spawnSync("tasklist", ["/FO", "CSV", "/NH"], { encoding: "utf8", windowsHide: true });
  const rows = [];
  for (const line of (res.stdout || "").split(/\r?\n/)) {
    const cells = [...line.matchAll(/"([^"]*)"/g)].map((m) => m[1]);
    if (cells.length >= 2 && images.some((i) => i.toLowerCase() === cells[0].toLowerCase())) rows.push({ image: cells[0], pid: Number(cells[1]) });
  }
  return rows;
}

/** Processes of ours that were not running in `before` (what a run left behind). */
export function newProcesses(before, images = OUR_IMAGES) {
  const old = new Set(before.map((p) => p.pid));
  return processes(images).filter((p) => !old.has(p.pid));
}

async function waitFor(fn, ms, step = 500) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    const v = await fn();
    if (v) return v;
    await new Promise((r) => setTimeout(r, step));
  }
  return null;
}

/**
 * Starts the app; resolves once its page answers on the CDP port. `detached` keeps it running
 * after this Node process exits (libuv otherwise ends children with their parent on Windows).
 */
export async function startApp({ exe, env, cdpPort, args = [], tag = "run", readyMs = 120000, detached = false }) {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const stdout = openSync(path.join(LOGS, `app-${tag}-${stamp}.out.txt`), "a");
  const stderr = openSync(path.join(LOGS, `app-${tag}-${stamp}.err.txt`), "a");
  const child = spawn(exe, args, { env: { ...process.env, ...env }, stdio: ["ignore", stdout, stderr], detached, windowsHide: false });
  const ready = await waitFor(async () => {
    if (child.exitCode !== null) throw new Error(`the app exited with ${child.exitCode} before its page was ready`);
    try {
      const res = await fetch(`http://127.0.0.1:${cdpPort}/json/list`);
      const pages = await res.json();
      return pages.find((p) => String(p.url).startsWith("http://tauri.localhost")) ?? null;
    } catch {
      return null;
    }
  }, readyMs);
  if (!ready) {
    // A native dialog of the app's own (a start problem) can hold the window back: photograph that
    // dialog only and read its texts (tools/dialog-shot.ps1), so the report says what it was.
    const shot = spawnSync(
      "powershell",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(path.dirname(fileURLToPath(import.meta.url)), "tools", "dialog-shot.ps1"),
        "-AppPid", String(child.pid), "-Out", path.join(LOGS, `start-dialog-${tag}-${stamp}.png`), "-TimeoutSec", "3"],
      { encoding: "utf8", windowsHide: true, timeout: 60000 },
    );
    const dialog = (shot.stdout || "").trim().split(/\r?\n/).pop() || "";
    // The window can be up with the debugging port silent: the WebView2 browser's flags, its
    // listening ports and any Edge or WebView2 policy say why (tools/cdp-diag.ps1).
    const diag = spawnSync(
      "powershell",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(path.dirname(fileURLToPath(import.meta.url)), "tools", "cdp-diag.ps1"), "-AppPid", String(child.pid)],
      { encoding: "utf8", windowsHide: true, timeout: 60000, env: { ...process.env, ...env } },
    );
    writeFileSync(path.join(LOGS, `start-cdp-${tag}-${stamp}.txt`), `${diag.stdout || ""}${diag.stderr || ""}`);
    child.kill();
    throw new Error(`no tauri.localhost page on CDP port ${cdpPort} within ${readyMs / 1000} s; app dialog: ${dialog || "(none read)"}; ${(diag.stdout || "").trim().replace(/\r?\n/g, " | ").slice(0, 900)}`);
  }
  return child;
}

/** Asks the running app to quit (`--quit-running`), then waits for every process of ours to end. */
export async function quitApp({ exe, env, child, timeoutMs = 45000 }) {
  spawnSync(exe, ["--quit-running"], { env: { ...process.env, ...env }, timeout: 30000, windowsHide: true });
  const exited = await waitFor(() => child.exitCode !== null, timeoutMs);
  if (!exited) {
    spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { windowsHide: true });
    return { quit: false, code: null };
  }
  return { quit: true, code: child.exitCode };
}
