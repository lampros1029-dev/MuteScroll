// node tools/reload.mjs [shot]: reload the page.
import { connect } from "../lib.mjs";
const s = await connect();
await s.page.reload();
await s.page.waitForTimeout(4000);
await s.shot(process.argv[2] || "reload");
console.log((await s.text()).slice(0, 600));
await s.finish("reload");