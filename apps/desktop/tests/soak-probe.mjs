#!/usr/bin/env node
// One soak sample from the running app's page (tests/soak.ps1). Prints one JSON line.
//   node tests/soak-probe.mjs ping   -> { ipc_ms, frame_ms, dom_nodes, heap_mb }
//   node tests/soak-probe.mjs ask "<question>" [timeout s] -> { status, first_ms, done_ms, chars }
// The debugging port comes from MSD_E2E_CDP_PORT (default 9333).
import { connect, listen } from "./e2e-native/lib.mjs";

const [mode = "ping", question = "What fee do they talk about?", timeoutS = "300"] = process.argv.slice(2);
const started = Date.now();
let s;
try {
  s = await connect();
} catch (err) {
  console.log(JSON.stringify({ error: `connect: ${err.message}` }));
  process.exit(1);
}
const { page } = s;
try {
  if (mode === "ping") {
    const t0 = Date.now();
    const r = await s.invoke("settings_get");
    const ipcMs = Date.now() - t0;
    // How long the page takes to paint a frame (a busy main thread shows here first).
    const frameMs = await page.evaluate(() => new Promise((resolve) => {
      const t = performance.now();
      requestAnimationFrame(() => requestAnimationFrame(() => resolve(performance.now() - t)));
    }));
    const dom = await page.evaluate(() => document.getElementsByTagName("*").length);
    const heap = await page.evaluate(() => (performance.memory ? performance.memory.usedJSHeapSize / 1048576 : null));
    console.log(JSON.stringify({ ok: r.ok, ipc_ms: ipcMs, frame_ms: Math.round(frameMs), dom_nodes: dom, heap_mb: heap === null ? null : Math.round(heap * 10) / 10, connect_ms: t0 - started }));
  } else if (mode === "ask") {
    await listen(page, ["chat://delta", "chat://done"]);
    await page.evaluate(() => (window.__ev = []));
    const t0 = await page.evaluate(() => performance.now());
    const res = await s.invoke("chat_ask", { question, chatbot: null, library: null, request_id: `soak-${Date.now()}`, conversation_id: null });
    let done = res.ok && res.value && res.value.status ? { t: await page.evaluate(() => performance.now()), p: res.value } : null;
    const until = Date.now() + Number(timeoutS) * 1000;
    while (!done && Date.now() < until) {
      done = await page.evaluate(() => (window.__ev || []).find((x) => x.e === "chat://done") || null);
      if (!done) await page.waitForTimeout(250);
    }
    const ev = await page.evaluate(() => window.__ev || []);
    const first = ev.find((x) => x.e === "chat://delta");
    console.log(JSON.stringify({
      ok: Boolean(done),
      status: done?.p?.status ?? (res.ok ? "no_done" : `error: ${res.error}`),
      first_ms: first ? Math.round(first.t - t0) : null,
      done_ms: done ? Math.round(done.t - t0) : null,
      chars: String(done?.p?.text ?? "").length,
    }));
  }
} catch (err) {
  console.log(JSON.stringify({ error: err.message }));
} finally {
  await s.browser.close().catch(() => undefined);
}
