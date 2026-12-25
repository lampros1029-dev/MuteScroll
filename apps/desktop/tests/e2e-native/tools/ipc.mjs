// node tools/ipc.mjs <command> '<json args>': invoke a Tauri command in the real window. MAXOUT caps the print.
import { connect } from "../lib.mjs";
const [cmd, raw] = process.argv.slice(2);
const s = await connect();
const t0 = Date.now();
const res = await s.invoke(cmd, raw ? JSON.parse(raw) : {});
console.log(JSON.stringify(res, null, 1).slice(0, Number(process.env.MAXOUT || 6000)));
console.log("ms", Date.now() - t0);
await s.browser.close().catch(() => undefined);