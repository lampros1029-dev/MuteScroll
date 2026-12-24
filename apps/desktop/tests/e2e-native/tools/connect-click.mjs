// node tools/connect-click.mjs <shot> [label] [index]: click the n-th button with that name (default the 2nd "Connect").
import { connect } from "../lib.mjs";
const [name = "connect-click", label = "Connect", index = "1"] = process.argv.slice(2);
const s = await connect();
const { page } = s;
const btns = page.getByRole("button", { name: label, exact: true });
console.log("count", await btns.count());
await btns.nth(Number(index)).click();
await page.waitForTimeout(3000);
await s.shot(name);
console.log((await s.text()).slice(300, 1500));
await s.finish(name);