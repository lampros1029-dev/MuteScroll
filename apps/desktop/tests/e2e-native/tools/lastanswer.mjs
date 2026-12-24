// node tools/lastanswer.mjs ["<question prefix>"] [transcript id]: the saved answer, and the transcript's length.
import { connect } from "../lib.mjs";
const [prefix = "Summarize", transcriptId] = process.argv.slice(2);
const s = await connect();
const r = await s.invoke("chat_list", {});
const hit = (r.value || []).find((c) => c.question.startsWith(prefix));
console.log("ANSWER_CHARS", hit ? hit.answer.length : null);
if (hit) console.log(hit.answer);
if (transcriptId) {
  const t = await s.invoke("transcript_read", { id: transcriptId });
  const segs = t.value?.segments || t.value || [];
  console.log("TRANSCRIPT_CHARS", Array.isArray(segs) ? segs.map((x) => x.text).join(" ").length : JSON.stringify(t.value).length);
}
await s.browser.close();