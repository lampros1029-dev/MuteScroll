// node tools/scrollcheck.mjs: does Settings open at the top after Ask was scrolled to the bottom?
import { connect } from "../lib.mjs";
const s = await connect();
const { page } = s;
const tops = () => page.evaluate(() => [...document.querySelectorAll("*")].filter((e) => e.scrollTop > 0).map((e) => `${e.tagName}.${(e.className || "").toString().slice(0, 30)} top=${e.scrollTop}`));
await page.getByRole("button", { name: "Ask", exact: true }).first().click();
await page.waitForTimeout(800);
await page.evaluate(() => { for (const e of document.querySelectorAll("*")) if (e.scrollHeight > e.clientHeight + 20) e.scrollTop = e.scrollHeight; });
await page.waitForTimeout(300);
console.log("after scroll on Ask", await tops());
await page.getByRole("button", { name: "Settings", exact: true }).first().click();
await page.waitForTimeout(1200);
console.log("on Settings", await tops());
await s.shot("settings-after-ask-scroll");
await s.finish("scrollcheck");