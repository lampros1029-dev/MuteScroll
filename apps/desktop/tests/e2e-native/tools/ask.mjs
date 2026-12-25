// node tools/ask.mjs <shot> "<question>" [--stop-at=ms] [--stop-after-first=ms] [--no-nav]
// Asks in the Ask screen and prints every chat event with its time, the streamed text, and
// the time from Stop to done when a stop option is given.
import { connect, listen } from "../lib.mjs";
const args = process.argv.slice(2);
const [name = "ask", question = ""] = args;
const opt = (k) => {
  const a = args.find((x) => x.startsWith(`--${k}`));
  if (!a) return undefined;
  const v = a.split("=")[1];
  return v === undefined ? true : v;
};
const s = await connect();
const { page } = s;
await listen(page);
await page.evaluate(() => (window.__ev = []));
if (!opt("no-nav")) {
  await page.getByRole("button", { name: "Ask", exact: true }).first().click();
  await page.waitForTimeout(800);
}
const box = page.getByRole("textbox", { name: /Ask about|Ρώτα/ }).first();
await box.fill(question);
const t0 = await page.evaluate(() => performance.now());
await box.press("Enter");
const stopAt = opt("stop-at") ? Number(opt("stop-at")) : null;
const stopAfterFirst = opt("stop-after-first") ? Number(opt("stop-after-first")) : null;
let tStopClick = null;
let done = null;
const deadline = Date.now() + Number(process.env.MSD_E2E_ASK_MS || 180000);
while (Date.now() < deadline) {
  const ev = await page.evaluate(() => window.__ev);
  done = ev.find((x) => x.e === "chat://done");
  if (done) break;
  const now = await page.evaluate(() => performance.now());
  const firstDelta = ev.find((x) => x.e === "chat://delta");
  if (tStopClick === null) {
    const due = (stopAt !== null && now - t0 >= stopAt) || (stopAfterFirst !== null && firstDelta && now - firstDelta.t >= stopAfterFirst);
    if (due) {
      const stop = page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first();
      tStopClick = await page.evaluate(() => performance.now());
      await stop.click({ timeout: 3000 });
      console.log("STOP clicked at", Math.round(tStopClick - t0), "ms after submit; deltas so far", ev.filter((x) => x.e === "chat://delta").length);
      await s.shot(`${name}-stopping`);
    }
  }
  await page.waitForTimeout(stopAt !== null || stopAfterFirst !== null ? 20 : 200);
}
const ev = await page.evaluate(() => window.__ev);
const deltas = ev.filter((x) => x.e === "chat://delta");
const text = deltas.map((d) => d.p.text).join("");
console.log("SUBMIT->first event ms", ev[0] ? Math.round(ev[0].t - t0) : null);
for (const x of ev.filter((x) => x.e !== "chat://delta")) {
  const p = { ...x.p };
  if (p.sources) p.sources = `${p.sources.length} sources`;
  if (p.candidates) p.candidates = `${p.candidates.length} candidates`;
  if (typeof p.text === "string" && p.text.length > 400) p.text = p.text.slice(0, 400) + "...";
  if (typeof p.answer === "string" && p.answer.length > 200) p.answer = p.answer.slice(0, 200) + "...";
  console.log(`+${Math.round(x.t - t0)}ms ${x.e} ${JSON.stringify(p).slice(0, 1500)}`);
}
console.log("FIRST_DELTA_MS", deltas[0] ? Math.round(deltas[0].t - t0) : null, "DELTAS", deltas.length, "CHARS", text.length);
if (done) console.log("DONE_MS", Math.round(done.t - t0), "STATUS", done.p.status);
if (tStopClick !== null && done) console.log("STOP->DONE_MS", Math.round(done.t - tStopClick));
console.log("STREAMED_TEXT", JSON.stringify(text.slice(0, 1200)));
await page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first().waitFor({ state: "detached", timeout: 15000 }).catch(() => console.log("Stop button still shown after 15 s"));
await page.waitForTimeout(800);
await s.shot(name);
console.log("MAIN\n" + (await page.locator("main").innerText().catch(() => "")).slice(-2500));
await s.finish(name);