// node tools/ask-fire.mjs "<question>": start an answer from a new chat and return once it streams
// (events stay recorded in window.__ev for tools/waitdone.mjs).
import { connect, listen } from "../lib.mjs";
const [question = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await listen(page, ["chat://delta", "chat://done"]);
await page.evaluate(() => (window.__ev = []));
await page.getByRole("button", { name: "Home", exact: true }).first().click();
await page.waitForTimeout(400);
await page.getByRole("button", { name: "Ask", exact: true }).first().click();
await page.waitForTimeout(600);
const nc = page.getByRole("button", { name: "New chat", exact: true });
if (await nc.isVisible().catch(() => false)) { await nc.click(); await page.waitForTimeout(400); }
const box = page.getByRole("textbox", { name: /Ask about/ }).first();
await box.fill(question);
await box.press("Enter");
for (let i = 0; i < 100; i++) {
  const n = await page.evaluate(() => window.__ev.filter((x) => x.e === "chat://delta").length);
  if (n >= 3) { console.log("streaming, deltas", n, new Date().toISOString()); break; }
  await page.waitForTimeout(50);
}
await s.shot("ask-fire-streaming");
await s.browser.close().catch(() => undefined);