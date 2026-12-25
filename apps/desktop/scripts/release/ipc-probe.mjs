#!/usr/bin/env node
// Test-only probe for smoke-install.ps1: connects to the WebView2 remote debugging port of an
// installed MuteScroll Desktop (started with WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=
// --remote-debugging-port=<port>), calls one of the app's own commands through the page's
// Tauri IPC, and prints one JSON line: {"ok":true,"value":...} or {"ok":false,"error":"..."}.
// Exit code 0 when the command answered. Never used by the app.
//
//   node scripts/release/ipc-probe.mjs <port> <command> [json args] [timeout seconds]
const port = Number(process.argv[2]);
const command = process.argv[3];
const args = process.argv[4] ? JSON.parse(process.argv[4]) : {};
const timeoutMs = Number(process.argv[5] ?? 60) * 1000;
if (!Number.isInteger(port) || port <= 0 || !command) {
  throw new Error("usage: ipc-probe.mjs <port> <command> [json args] [timeout seconds]");
}
const deadline = Date.now() + timeoutMs;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let ws = null;
let done = false;
const finish = (result) => {
  if (done) return;
  done = true;
  console.log(JSON.stringify(result));
  process.exitCode = result.ok ? 0 : 1;
  clearTimeout(watchdog);
  if (ws) {
    ws.onclose = null;
    try {
      ws.close();
    } catch {
      // already closed
    }
  }
  // Node on Windows aborts if process.exit() runs while a WebSocket is still closing.
  setTimeout(() => process.exit(), 1500);
};
const watchdog = setTimeout(() => finish({ ok: false, error: "timed out" }), timeoutMs + 5000);
process.on("unhandledRejection", (err) => finish({ ok: false, error: `probe error: ${err?.message ?? err}` }));

let page = null;
while (!page && Date.now() < deadline) {
  try {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    page = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl) ?? null;
  } catch {
    // the WebView2 browser process is not up yet
  }
  if (!page) await sleep(500);
}
if (!page) finish({ ok: false, error: `no page on port ${port}` });
if (done) await new Promise(() => {});
ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = () => reject(new Error("could not connect to the page"));
});
ws.onclose = () => finish({ ok: false, error: "the page closed (did the app exit?)" });
let nextId = 0;
const pending = new Map();
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  }
};
const send = (method, params = {}) =>
  new Promise((resolve) => {
    nextId += 1;
    pending.set(nextId, resolve);
    ws.send(JSON.stringify({ id: nextId, method, params }));
  });
// Wait until the page has its IPC bridge, then call the command.
while (!done && Date.now() < deadline) {
  const ready = await send("Runtime.evaluate", {
    expression: "Boolean(window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke)",
    returnByValue: true,
  });
  if (ready.result?.result?.value === true) break;
  await sleep(500);
}
const call = await send("Runtime.evaluate", {
  expression: `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args)}).then(
    (value) => JSON.stringify({ ok: true, value }),
    (error) => JSON.stringify({ ok: false, error: String(error) }))`,
  awaitPromise: true,
  returnByValue: true,
});
const value = call.result?.result?.value;
finish(value ? JSON.parse(value) : { ok: false, error: JSON.stringify(call.result ?? call).slice(0, 300) });
