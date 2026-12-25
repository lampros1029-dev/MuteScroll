// node tools/chatbot.mjs "<name>" "<description>" "<library>" "<starter question>": create a chat profile.
import { connect } from "../lib.mjs";
const [botName = "Kitchen helper", description = "Answers only from the Kitchen library.", library = "Kitchen", starter = "How much salt goes into the dough?"] = process.argv.slice(2);
const s = await connect();
const { page } = s;
await page.getByRole("button", { name: "New chat profile", exact: true }).click();
await page.waitForTimeout(800);
await page.getByRole("textbox", { name: "Name", exact: true }).fill(botName);
await page.getByRole("textbox", { name: "Description", exact: true }).fill(description);
await page.getByRole("checkbox", { name: library, exact: true }).check();
await page.getByRole("textbox", { name: "Starter question 1" }).fill(starter);
await s.shot("chatbot-form");
await page.getByRole("button", { name: "Save chat profile", exact: true }).click();
await page.waitForTimeout(1500);
await s.shot("chatbot-saved");
console.log((await s.text()).slice(250, 1400));
console.log(JSON.stringify(await s.invoke("chatbot_list", {})).slice(0, 1500));
await s.finish("chatbot");