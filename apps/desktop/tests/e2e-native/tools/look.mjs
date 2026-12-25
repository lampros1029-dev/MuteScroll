// node tools/look.mjs <shot-name> [click-text ...]: optional clicks (accessible name of a
// button, link, tab, radio or menu item; "=" prefix for exact, "wait:<ms>", "key:<Key>",
// "type:<text>"), then a screenshot, the page text and the visible controls.
import { connect } from "../lib.mjs";
const [name = "look", ...clicks] = process.argv.slice(2);
const s = await connect();
const { page } = s;
for (const label of clicks) {
  if (label.startsWith("wait:")) { await page.waitForTimeout(Number(label.slice(5))); continue; }
  if (label.startsWith("key:")) { await page.keyboard.press(label.slice(4)); continue; }
  if (label.startsWith("type:")) { await page.keyboard.type(label.slice(5)); continue; }
  const exact = label.startsWith("=");
  const text = exact ? label.slice(1) : label;
  const target = page.getByRole("button", { name: text, exact }).or(page.getByRole("link", { name: text, exact })).or(page.getByRole("tab", { name: text, exact })).or(page.getByRole("radio", { name: text, exact })).or(page.getByRole("menuitem", { name: text, exact })).first();
  await target.click({ timeout: 10000 });
  console.log("CLICKED", label);
  await page.waitForTimeout(700);
}
await page.waitForTimeout(500);
await s.shot(name);
console.log("TEXT\n" + (await s.text()).slice(0, 2500));
const controls = await page.evaluate(() =>
  [...document.querySelectorAll("button, a, input, select, textarea, [role=radio], [role=tab], [role=switch], [role=checkbox]")]
    .filter((e) => e.offsetParent !== null)
    .map((e) => `${e.tagName.toLowerCase()}[${e.getAttribute("role") || e.type || ""}] ${(e.getAttribute("aria-label") || e.innerText || e.value || e.placeholder || "").trim().replace(/\s+/g, " ").slice(0, 60)}`)
    .slice(0, 60),
);
console.log("CONTROLS\n" + controls.join("\n"));
await s.finish(name);