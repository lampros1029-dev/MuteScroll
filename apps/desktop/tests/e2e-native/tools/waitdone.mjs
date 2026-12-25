// node tools/waitdone.mjs: wait (60 s) for the chat://done that tools/ask-fire.mjs started.
import { connect } from "../lib.mjs";
const s = await connect();
for (let i = 0; i < 120; i++) {
  const ev = await s.page.evaluate(() => window.__ev || []);
  const done = ev.find((x) => x.e === "chat://done");
  if (done) { console.log("DONE", done.p.status, "chars", (done.p.answer || done.p.text || "").length, "deltas", ev.filter((x) => x.e === "chat://delta").length, new Date().toISOString()); break; }
  await new Promise((r) => setTimeout(r, 500));
}
console.log("visible", await s.page.evaluate(() => document.visibilityState));
await s.browser.close();