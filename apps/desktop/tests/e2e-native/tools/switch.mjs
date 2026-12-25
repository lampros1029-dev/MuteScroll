// node tools/switch.mjs <shot> "<switch label>": toggle a switch and print its state before and after.
import { connect } from "../lib.mjs";
const [name = "switch", label = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
const sw = page.getByRole("switch", { name: label }).first();
console.log("before", await sw.isChecked());
await sw.click();
await page.waitForTimeout(4000);
console.log("after", await sw.isChecked());
await s.shot(name);
console.log((await s.text()).slice(0, 3000));
await s.finish(name);