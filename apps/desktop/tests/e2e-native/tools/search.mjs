// node tools/search.mjs <shot-name> "<query>": search in the Search screen.
import { connect } from "../lib.mjs";
const [name = "search", query = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await page.getByRole("button", { name: "Search", exact: true }).first().click();
await page.waitForTimeout(600);
const box = page.getByRole("searchbox").first();
await box.fill("");
const t0 = Date.now();
await box.fill(query);
await box.press("Enter");
await page.waitForTimeout(2500);
console.log("elapsed(ms incl 2.5s wait)", Date.now() - t0);
await s.shot(name);
console.log((await page.locator("main").innerText().catch(() => s.text())).slice(0, 3000));
await s.finish(name);