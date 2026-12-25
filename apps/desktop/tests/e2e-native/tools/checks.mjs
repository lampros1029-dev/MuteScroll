// node tools/checks.mjs <ready|search|ask|refuse|summary|greek|offline>: the native checks the
// wave-2 final fixes were proven with (real debug app over CDP). The ask and summary steps expect
// the sample corpus they name (sourdough, sleep research); run.mjs is the self-contained suite.
import { connect } from "../lib.mjs";
const step = process.argv[2];
const s = await connect();
const { page } = s;
const out = (k, v) => console.log(k, typeof v === "string" ? v : JSON.stringify(v));
async function nav(label) {
  await page.getByRole("button", { name: label, exact: true }).first().click();
  await page.waitForTimeout(700);
}
async function listen() {
  await page.evaluate(async () => {
    window.__ev = [];
    if (window.__evInstalled) return;
    window.__evInstalled = true;
    const I = window.__TAURI_INTERNALS__;
    for (const e of ["chat://done"]) {
      await I.invoke("plugin:event|listen", {
        event: e,
        target: { kind: "Any" },
        handler: I.transformCallback((ev) => window.__ev.push({ e, p: ev.payload })),
      });
    }
  });
}
async function ask(question, summary = false) {
  await listen();
  await page.evaluate(() => (window.__ev = []));
  const box = page.getByRole("textbox", { name: /Ask about|Ρώτα/ }).first();
  await box.fill(question);
  if (summary) {
    await page.getByRole("button", { name: /Summarize|Σύνοψη|Περίληψη/ }).first().click();
  } else {
    await box.press("Enter");
  }
  const deadline = Date.now() + 240000;
  while (Date.now() < deadline) {
    const done = await page.evaluate(() => window.__ev.find((x) => x.e === "chat://done"));
    if (done) {
      await page.getByRole("button", { name: /^(Stop|Διακοπή)/ }).first().waitFor({ state: "detached", timeout: 15000 }).catch(() => {});
      await page.waitForTimeout(800);
      return done.p;
    }
    await page.waitForTimeout(300);
  }
  return null;
}
if (step === "ready") {
  for (let i = 0; i < 120; i++) {
    const st = await s.invoke("chat_status");
    if (st.ok && st.value && st.value.ready) { out("CHAT_READY", st.value); break; }
    await page.waitForTimeout(1000);
  }
  out("RUNTIME", (await s.invoke("runtime_status")).value);
}
if (step === "search") {
  await nav("Search");
  const box = page.getByRole("searchbox").first();
  await box.fill("zebra quokka xylophone");
  await page.waitForTimeout(2500);
  const main = await page.locator("body").innerText();
  out("HINT_SHOWN", main.includes("Your transcripts may not cover this."));
  out("ASSISTANT_NOTE_SHOWN", main.includes("Tell the user"));
  await s.shot("final-01-search-none");
}
if (step === "ask") {
  await nav("Ask");
  const done = await ask("What hydration does the sourdough dough use?");
  out("STATUS", done?.status);
  out("ANSWER", done?.text);
  for (const src of done?.sources ?? []) {
    out("SOURCE", { n: src.n, title: src.title, timestamp: src.timestamp, end: src.end_timestamp, open_url: src.open_url, quote_lines: src.quote.split("\n").length, window_lines: src.text.split("\n").length, quote: src.quote });
  }
  out("CITED", done?.cited);
  const showMore = await page.getByRole("button", { name: "Show the whole passage" }).count();
  out("SHOW_MORE_BUTTONS", showMore);
  const openAt = await page.getByRole("button", { name: /^Open at / }).allInnerTexts();
  out("OPEN_AT", openAt);
  await s.shot("final-02-ask-focused-quote");
  const again = await page.getByRole("button", { name: "Ask again" }).count();
  const searchFor = await page.getByRole("button", { name: "Search for this instead" }).count();
  out("ANSWER_ACTIONS", { again, searchFor });
}
if (step === "refuse") {
  await nav("Ask");
  const done = await ask("Who won the football world cup final?");
  out("STATUS", done?.status);
  out("TEXT", done?.text);
  const btn = page.getByRole("button", { name: "Search instead" }).last();
  out("SEARCH_INSTEAD", await btn.count());
  await s.shot("final-03-ask-refused");
  await btn.click();
  await page.waitForTimeout(1500);
  out("SEARCH_VALUE", await page.getByRole("searchbox").first().inputValue());
  await s.shot("final-04-search-instead");
}
if (step === "summary") {
  await listen();
  await page.evaluate(() => (window.__ev = []));
  const hits = (await s.invoke("search_query", { query: "sleep research", limit: 5 })).value;
  const hit = (hits?.results ?? []).find((h) => /sleep/i.test(h.title)) ?? hits?.results?.[0];
  out("TRANSCRIPT", { id: hit?.transcript_id, title: hit?.title });
  const started = Date.now();
  const res = await s.invoke("chat_ask", {
    question: `Summarize «${hit?.title}»`, chatbot: null, library: null, transcript_id: hit?.transcript_id,
    request_id: `final-sum-${Date.now()}`, summary: true, conversation_id: null,
  });
  let done = res.value;
  for (let i = 0; i < 240 && !done; i++) {
    done = await page.evaluate(() => window.__ev.find((x) => x.e === "chat://done")?.p);
    if (!done) await page.waitForTimeout(1000);
  }
  out("MS", Date.now() - started);
  out("STATUS", done?.status);
  out("BULLETS", (done?.text ?? "").split("\n").filter((l) => /^\s*[-*•]\s/.test(l)).length);
  out("BADGES", (done?.badges ?? []).map((b) => b.kind + ": " + b.detail));
  out("TEXT", (done?.text ?? "").slice(0, 1200));
}
if (step === "greek") {
  await s.invoke("settings_set", { language: "el" });
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "el"));
  await page.reload();
  await page.waitForTimeout(4000);
  await nav("Ερώτηση");
  const combo = await page.getByRole("combobox", { name: "Προφίλ συνομιλίας" }).first().innerText().catch((e) => String(e));
  out("PROFILE_SELECTOR", combo);
  const main = await page.locator("body").innerText();
  out("ENGLISH_DEFAULT_SHOWN", main.includes("Ask my transcripts") || main.includes("Where was it said?"));
  await s.shot("final-06-el-ask");
  await nav("Βιβλιοθήκες");
  const libs = await page.locator("body").innerText();
  out("ALL_TRANSCRIPTS_ENGLISH", libs.includes("All transcripts"));
  out("ALL_TRANSCRIPTS_GREEK", libs.includes("Όλες οι απομαγνητοφωνήσεις"));
  await s.shot("final-07-el-libraries");
  await nav("Στοιχεία");
  await s.shot("final-08-el-components");
  await s.invoke("settings_set", { language: "en" });
  await page.evaluate(() => localStorage.setItem("ms_desktop_language", "en"));
  await page.reload();
  await page.waitForTimeout(4000);
}
if (step === "offline") {
  await nav("Components");
  await s.invoke("settings_set", { offline: true });
  await page.evaluate(() => window.dispatchEvent(new Event("ms-settings-changed")));
  await page.waitForTimeout(1500);
  const main = await page.locator("body").innerText();
  out("OFFLINE_BANNER", main.includes("Offline mode is on. Downloads wait until you turn it off."));
  const footer = await page.getByRole("status").first().innerText().catch(() => "");
  out("FOOTER", footer.replace(/\s+/g, " ").slice(0, 200));
  await s.shot("final-09-offline");
  await page.getByRole("button", { name: "Turn off offline mode" }).first().click();
  await page.waitForTimeout(1500);
  const after = await s.invoke("settings_get");
  out("OFFLINE_AFTER", after.value?.offline);
  const rows = (await s.invoke("components_list")).value ?? [];
  out("ROWS", rows.map((r) => ({ id: r.id, status: r.status, error_kind: r.error_kind, url: r.url ? r.url.slice(0, 60) : null })));
}
await s.finish(step);
