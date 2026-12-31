// node tools/summary.mjs <shot> "<transcript title>": open the transcript in Libraries and summarize it.
import { connect, listen } from "../lib.mjs";
const [name = "summary", title = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await listen(page);
await page.evaluate(() => (window.__ev = []));
await page.getByRole("button", { name: "Libraries", exact: true }).first().click();
await page.waitForTimeout(1000);
await page.getByText(title, { exact: true }).first().click();
await page.waitForTimeout(1200);
await s.shot(`${name}-reader`);
const t0 = await page.evaluate(() => performance.now());
await page.getByRole("button", { name: /^(Summarize this transcript|Περίληψη)/ }).first().click();
let done = null;
for (let i = 0; i < 900 && !done; i++) {
  await page.waitForTimeout(200);
  const ev = await page.evaluate(() => window.__ev);
  done = ev.find((x) => x.e === "chat://done");
  if (i === 15) await s.shot(`${name}-progress`);
}
const ev = await page.evaluate(() => window.__ev);
for (const x of ev.filter((x) => x.e !== "chat://delta")) {
  const p = { ...x.p };
  delete p.sources; delete p.citations; delete p.closest;
  console.log(`+${Math.round(x.t - t0)}ms ${x.e} ${JSON.stringify(p).slice(0, 900)}`);
}
const deltas = ev.filter((x) => x.e === "chat://delta");
console.log("FIRST_DELTA_MS", deltas[0] ? Math.round(deltas[0].t - t0) : null, "DONE_MS", done ? Math.round(done.t - t0) : null);
await page.waitForTimeout(800);
await s.shot(name);
console.log((await s.text()).slice(0, 2500));
await s.finish(name);