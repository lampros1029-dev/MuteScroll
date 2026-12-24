// node tools/fill.mjs <shot> <label-regex> <value> [button to click after ...]
import { connect } from "../lib.mjs";
const [name = "fill", label = ".", value = "", ...clicks] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await page.getByRole("textbox", { name: new RegExp(label) }).first().fill(value);
for (const c of clicks) {
  await page.getByRole("button", { name: c, exact: true }).first().click({ timeout: 8000 });
  await page.waitForTimeout(800);
}
await page.waitForTimeout(500);
await s.shot(name);
console.log((await s.text()).slice(0, 1800));
await s.finish(name);