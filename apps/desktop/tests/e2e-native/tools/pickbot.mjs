// node tools/pickbot.mjs "<chat profile>": pick a chat profile in Ask (new chat first).
import { connect } from "../lib.mjs";
const [bot = ""] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await page.getByRole("button", { name: "Ask", exact: true }).first().click();
await page.waitForTimeout(800);
const nc = page.getByRole("button", { name: "New chat", exact: true });
if (await nc.isVisible().catch(() => false)) { await nc.click(); await page.waitForTimeout(500); }
await page.getByRole("combobox").first().click();
await page.waitForTimeout(400);
await page.getByRole("option", { name: bot }).first().click();
await page.waitForTimeout(600);
await s.shot("ask-profile-picked");
console.log((await s.text()).slice(250, 900));
await s.finish("pickbot");