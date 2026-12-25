// node tools/probe.mjs [shot-name]: what the real app shows (URL, title, IPC, text, errors).
import { connect } from "../lib.mjs";
const shot = process.argv[2] || "probe";
const s = await connect();
const { page } = s;
await page.waitForLoadState("domcontentloaded");
await page.waitForTimeout(2500);
console.log("URL", page.url());
console.log("TITLE", await page.title());
console.log("TAURI_IPC", await page.evaluate(() => typeof window.__TAURI_INTERNALS__ !== "undefined"));
console.log("TEXT\n" + (await s.text()).slice(0, 1500));
await s.shot(shot);
await s.finish(shot);