// Writes every MuteScroll export format for a few sample transcriptions, using the real hosted
// exporters (read-only import of apps/api-mcp/dist/export/formatters.js) plus a port of the
// website's "Copy as Markdown" (apps/web/src/lib/transcript/markdown.ts).
//
// Run from the repo root after `npm run build -w packages/shared && npm run build -w apps/api-mcp`:
//   node apps/desktop/crates/msd-ingest/tests/fixtures/generate.mjs
// The Rust test `tests/exporter_fixtures.rs` parses each file and compares it with `<name>.expected.json`.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../../../../../..");
const formatters = await import(pathToFileURL(join(repo, "apps/api-mcp/dist/export/formatters.js")).href);
const { parseExportOptions } = await import(pathToFileURL(join(repo, "apps/api-mcp/dist/export/options.js")).href);
const out = join(here, "exports");
const options = join(here, "options");
mkdirSync(out, { recursive: true });
mkdirSync(options, { recursive: true });

/** Export settings of the website (apps/web/src/lib/transcript/export-settings.ts) as the API reads them. */
const OPTIONS = {
  "no-times": { timestamps: "off" },
  "no-times-details": { timestamps: "off", details: "on" },
  "no-times-bare": { timestamps: "off", details: "off", speakers: "off" },
  paragraphs: { layout: "paragraphs", details: "on" },
  "paragraphs-no-times": { layout: "paragraphs", timestamps: "off", details: "on" },
  details: { details: "on" },
  bare: { details: "off", speakers: "off" },
};

/** Fixed sample transcriptions (operator-authored text; no third-party speech). */
const samples = [
  {
    job: "job_0f1e2d3c-4b5a-4968-8776-655443322110",
    source_url: "https://www.youtube.com/watch?v=Abc123XyZ_0",
    options: true,
    transcription: {
      metadata: { platform: "youtube", content_type: "video", title: "Pricing interview", author: "Ada Lovelace", duration_seconds: 125 },
      language: "en",
      method: "captions",
      segments: [
        { start: 0.0, end: 4.2, speaker: null, text: "Welcome back to the show." },
        { start: 4.2, end: 9.8, speaker: null, text: "Today we talk about pricing and the 3.5% fee." },
        { start: 12.0, end: 21.5, speaker: null, text: "We kept the words as they were said, and every answer shows where it was said in the recording, with a timestamp you can open." },
        { start: 21.5, end: 30.0, speaker: null, text: "Costs went from 1,000 to 1,250 dollars & taxes <included>." },
        { start: 95.25, end: 125.0, speaker: null, text: "Thanks for listening." },
      ],
      uncertain_spans: [{ start: 22.0, end: 23.0, text: "1,250", reason: "low_confidence" }],
    },
  },
  {
    job: "job_11111111-2222-4333-8444-555555555555",
    source_url: null,
    options: true,
    transcription: {
      metadata: { platform: "upload", content_type: "audio", title: "Ομιλία για την οικονομία", author: null, duration_seconds: 64.5 },
      language: "el",
      method: "asr",
      segments: [
        { start: 0.5, end: 6.0, speaker: "Speaker 1", text: "Καλημέρα σε όλους." },
        { start: 6.0, end: 14.0, speaker: "Speaker 2", text: "Η οικονομία της Ελλάδας μεγάλωσε 3,5% πέρσι;" },
        { start: 14.0, end: 30.0, speaker: "Speaker 1", text: "Κρατήσαμε τα λόγια όπως ειπώθηκαν, χωρίς αλλαγές στους αριθμούς, όπως το 1.000 και το 2.500 ευρώ." },
        { start: 40.0, end: 64.5, speaker: "Speaker 2", text: "Ευχαριστούμε πολύ." },
      ],
      uncertain_spans: [],
    },
  },
  {
    job: "job_22222222-3333-4444-8555-666666666666",
    source_url: "https://vimeo.com/76979871",
    transcription: {
      metadata: { platform: "vimeo", content_type: "video", title: "Long_talk [part *1*]", author: null, duration_seconds: 3725 },
      language: "en",
      method: "captions_auto",
      segments: [
        { start: 0, end: 5, speaker: null, text: "Opening line" },
        { start: 1800.4, end: 1806, speaker: null, text: "Halfway through the talk we discuss the roadmap." },
        { start: 3723.0, end: 3725.0, speaker: null, text: "Goodbye" },
      ],
      uncertain_spans: [],
    },
  },
];

function transcriptText(t) {
  const total = t.metadata.duration_seconds ?? 0;
  return t.segments
    .map((s) => `${stamp(s.start, total)} ${s.speaker ? `${s.speaker}: ` : ""}${s.text.trim()}`)
    .join("\n");
}

function stamp(seconds, total) {
  const whole = Math.floor(Math.max(0, seconds));
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  const pad = (v) => String(v).padStart(2, "0");
  return total >= 3600 ? `[${pad(h)}:${pad(m)}:${pad(s)}]` : `[${pad(h * 60 + m)}:${pad(s)}]`;
}

// Port of apps/web/src/lib/transcript/markdown.ts buildMarkdown (website "Copy as Markdown").
function copyMarkdown(t, sourceUrl) {
  const duration = t.metadata.duration_seconds ?? 0;
  const title = t.metadata.title?.trim() || "Transcript";
  const platform =
    t.metadata.platform === "upload" ? "Uploaded file" : t.metadata.platform === "unknown" ? "Unknown source" : t.metadata.content_type === "audio" ? "Public link" : "Public video";
  const facts = [`Platform: ${platform}`];
  if (t.metadata.author) facts.push(`Author: ${t.metadata.author}`);
  facts.push(`Duration: ${formatDuration(duration)}`);
  if (t.language) facts.push(`Language: ${new Intl.DisplayNames(["en"], { type: "language" }).of(t.language)}`);
  const methods = { captions: "Platform captions", captions_auto: "Auto-generated captions", asr: "Speech recognition" };
  facts.push(`Method: ${methods[t.method] ?? "Transcribed from audio"}`);
  if (sourceUrl) facts.push(`Source: ${sourceUrl}`);
  const numbers = new Map();
  for (const s of t.segments) if (s.speaker !== null && !numbers.has(s.speaker)) numbers.set(s.speaker, numbers.size + 1);
  const lines = t.segments.map((s) => {
    const n = s.speaker === null ? null : numbers.get(s.speaker);
    return `${stamp(s.start, duration)} ${n ? `Speaker ${n}: ` : ""}${s.text.trim()}`;
  });
  return [`# ${title}`, "", facts.join(" · "), "", ...lines, ""].join("\n");
}

function formatDuration(seconds) {
  const whole = Math.floor(Math.max(0, seconds));
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  const pad = (v) => String(v).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

for (const sample of samples) {
  const t = { ...sample.transcription, transcript_text: "", on_screen_references: [], partial: null, credits_charged: 1 };
  t.transcript_text = transcriptText(t);
  const base = `transcript-${sample.job}`;
  for (const format of formatters.EXPORT_FORMATS) {
    const rendered = formatters.renderExport(format, t);
    const bytes = rendered.encoding === "latin1" ? Buffer.from(rendered.body, "latin1") : Buffer.from(rendered.body, "utf8");
    writeFileSync(join(out, `${base}.${format}`), bytes);
  }
  const view = { ...t, metadata: { ...t.metadata, source_url: sample.source_url } };
  writeFileSync(join(out, `rest-${sample.job}.json`), `${JSON.stringify({ status: "completed", job_id: sample.job, transcription: view }, null, 2)}\n`);
  writeFileSync(join(out, `copy-${sample.job}.md`), copyMarkdown(t, sample.source_url));
  // The website's export settings: every way a person can change what the file holds.
  if (sample.options) {
    for (const [name, query] of Object.entries(OPTIONS)) {
      const parsed = parseExportOptions(new URLSearchParams(query));
      if (!parsed.ok) throw new Error(`${name}: ${parsed.parameter}`);
      for (const format of ["txt", "md", "docx"]) {
        const rendered = formatters.renderExport(format, t, parsed.options);
        writeFileSync(join(options, `${name}-${sample.job}.${format}`), Buffer.from(rendered.body, rendered.encoding ?? "utf8"));
      }
    }
  }
  writeFileSync(
    join(out, `${base}.expected.json`),
    `${JSON.stringify(
      {
        job_id: sample.job,
        title: t.metadata.title,
        language: t.language,
        duration_s: t.metadata.duration_seconds,
        source_url: sample.source_url,
        segments: t.segments.map((s) => ({ start_ms: Math.round(s.start * 1000), text: s.text, speaker: s.speaker })),
      },
      null,
      2,
    )}\n`,
  );
}
console.log(`wrote ${samples.length} samples x ${formatters.EXPORT_FORMATS.length + 2} formats to ${out}`);
