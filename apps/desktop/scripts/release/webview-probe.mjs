#!/usr/bin/env node
// Test-only probe for smoke-install.ps1 (lane L7 `package`): connects to the WebView2 remote
// debugging port of an installed MuteScroll Desktop started with
// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port>, waits until the app's
// #root element has content, and prints one JSON line:
//   {"rendered":true,"url":"http://tauri.localhost/","chars":1234,"firstLines":[...],"consoleErrors":[...]}
// Exit code 0 when the UI rendered within the timeout, 1 otherwise. Never used by the app.
//
//   node scripts/release/webview-probe.mjs <port> [timeout seconds]
const port = Number(process.argv[2]);
const timeoutMs = Number(process.argv[3] ?? 60) * 1000;
if (!Number.isInteger(port) || port <= 0) throw new Error("usage: webview-probe.mjs <port> [timeout seconds]");
const deadline = Date.now() + timeoutMs;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function pageTarget() {
  while (Date.now() < deadline) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const page = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
      if (page) return page;
    } catch {
      // the WebView2 browser process is not up yet
    }
    await sleep(500);
  }
  return null;
}

const result = { rendered: false, url: null, chars: 0, firstLines: [], consoleErrors: [] };
let ws = null;
let done = false;
// One answer whatever happens: the page may close (the app exits) while a request is pending.
// The socket is closed before the process ends: Node 26 on Windows aborts with a libuv assertion
// (UV_HANDLE_CLOSING) when process.exit() runs while a WebSocket is still closing.
const finish = (error) => {
  if (done) return;
  done = true;
  if (error && !result.rendered) result.error = error;
  console.log(JSON.stringify(result));
  process.exitCode = result.rendered ? 0 : 1;
  clearTimeout(watchdog);
  if (ws) {
    ws.onclose = null;
    try {
      ws.close();
    } catch {
      // already closed
    }
  }
  setTimeout(() => process.exit(), 1500);
};
const watchdog = setTimeout(() => finish("timed out"), timeoutMs + 5000);
process.on("unhandledRejection", (err) => finish(`probe error: ${err?.message ?? err}`));
const page = await pageTarget();
if (!page) finish(`no page on port ${port}`);
if (done) await new Promise(() => {}); // finish() ends the process
result.url = page.url;
ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  ws.onopen = resolve;
  ws.onerror = () => reject(new Error("could not connect to the page"));
});
ws.onclose = () => finish("the page closed (did the app exit?)");
let nextId = 0;
const pending = new Map();
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  } else if (msg.method === "Log.entryAdded" && msg.params.entry.level === "error") {
    if (result.consoleErrors.length < 10) result.consoleErrors.push(msg.params.entry.text.slice(0, 200));
  } else if (msg.method === "Runtime.exceptionThrown") {
    const d = msg.params.exceptionDetails;
    if (result.consoleErrors.length < 10) result.consoleErrors.push(`exception: ${(d.exception?.description ?? d.text).slice(0, 200)}`);
  }
};
const send = (method, params = {}) =>
  new Promise((resolve) => {
    nextId += 1;
    pending.set(nextId, resolve);
    ws.send(JSON.stringify({ id: nextId, method, params }));
  });
await send("Runtime.enable");
await send("Log.enable");
while (!done && Date.now() < deadline) {
  const r = await send("Runtime.evaluate", {
    expression:
      "(() => { const root = document.getElementById('root'); const text = root ? root.innerText : ''; return JSON.stringify({ ready: document.readyState, children: root ? root.childElementCount : 0, text: text.slice(0, 2000) }); })()",
    returnByValue: true,
  });
  const v = JSON.parse(r.result?.result?.value ?? "{}");
  if (v.children > 0 && v.text.trim().length > 0) {
    result.rendered = true;
    result.chars = v.text.length;
    result.firstLines = v.text
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean)
      .slice(0, 3);
    break;
  }
  await sleep(1000);
}
finish(result.rendered ? null : "no content in #root before the timeout");
