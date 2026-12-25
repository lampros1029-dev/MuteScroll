// node tools/findchat.mjs "<text in the question>": saved chats whose question contains the text.
import { connect } from "../lib.mjs";
const s = await connect();
const r = await s.invoke("chat_list", {});
for (const c of (r.value || []).filter((c) => c.question.includes(process.argv[2] || ""))) console.log(JSON.stringify({ q: c.question.slice(0, 90), answer_chars: c.answer.length, tail: c.answer.slice(-160) }));
await s.browser.close();