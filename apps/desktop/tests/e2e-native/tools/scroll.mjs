// node tools/scroll.mjs <shot> [top|bottom|<px>]: scroll every scrollable element, then a screenshot.
import { connect } from "../lib.mjs";
const [name = "scroll", where = "bottom"] = process.argv.slice(2);
const s = await connect();
await s.page.evaluate((where) => {
  const els = [...document.querySelectorAll("*")].filter((e) => e.scrollHeight > e.clientHeight + 20 && getComputedStyle(e).overflowY !== "visible" && getComputedStyle(e).overflowY !== "hidden");
  for (const e of els) e.scrollTop = where === "top" ? 0 : where === "bottom" ? e.scrollHeight : Number(where);
}, where);
await s.page.waitForTimeout(500);
await s.shot(name);
await s.finish(name);