// node tools/connect-ui.mjs <shot> "<assistant tab>": Connect screen, pick an assistant, preview the change.
import { connect } from "../lib.mjs";
const [name = "connect", tab = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await page.getByRole("button", { name: "Connect", exact: true }).first().click();
await page.waitForTimeout(1200);
await page.getByRole("button", { name: tab, exact: true }).click();
await page.waitForTimeout(1000);
await s.shot(`${name}-tab`);
await page.getByRole("button", { name: "Show what will change", exact: true }).click();
await page.waitForTimeout(1500);
await s.shot(`${name}-preview`);
console.log((await page.getByRole("dialog").innerText().catch(() => "(no dialog)")).slice(0, 2500));
await s.finish(name);