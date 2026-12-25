// node tools/allow.mjs <shot> [button label]: answer the assistant approval dialog (default "Allow").
import { connect } from "../lib.mjs";
const [name = "allow", label = "Allow"] = process.argv.slice(2);
const s = await connect();
const { page } = s;
const dialog = page.getByRole("dialog");
console.log("dialogs", await dialog.count());
const btn = dialog.getByRole("button", { name: label, exact: true });
console.log("buttons", await btn.count());
await btn.first().click();
await page.waitForTimeout(1500);
console.log("dialogs after", await page.getByRole("dialog").count());
console.log(JSON.stringify(await s.invoke("assistants_decide_client", {})));
await s.shot(name);
await s.finish(name);