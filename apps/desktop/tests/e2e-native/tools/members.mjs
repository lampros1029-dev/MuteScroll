// node tools/members.mjs <shot> "<library>" "<transcript title>" ...: choose a library's transcripts.
import { connect } from "../lib.mjs";
const [name = "members", library = "Kitchen", ...titles] = process.argv.slice(2);
const s = await connect();
const { page } = s;
const menu = page.getByRole("menuitem", { name: "Choose transcripts" });
if (!(await menu.isVisible().catch(() => false))) {
  await page.getByRole("button", { name: `Actions for ${library}` }).click();
  await page.waitForTimeout(400);
}
await page.getByRole("menuitem", { name: "Choose transcripts" }).click();
await page.waitForTimeout(800);
for (const t of titles) await page.getByRole("checkbox", { name: t, exact: true }).first().check();
await s.shot(`${name}-dialog`);
await page.getByRole("button", { name: "Save", exact: true }).click();
await page.waitForTimeout(1500);
await s.shot(name);
console.log((await s.text()).slice(300, 1500));
await s.finish(name);