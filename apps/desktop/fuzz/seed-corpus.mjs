#!/usr/bin/env node
// Seeds a corpus folder per fuzz target from crates/msd-ingest/tests/fixtures/exports.
//   node fuzz/seed-corpus.mjs --out <dir>      -> <dir>/<target>/<fixture file>
import { copyFileSync, mkdirSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const fixtures = path.resolve(here, "../crates/msd-ingest/tests/fixtures/exports");
const SEEDS = {
  ingest_bytes: () => true,
  txt: (f) => f.endsWith(".txt"),
  markdown_api: (f) => f.startsWith("transcript-") && f.endsWith(".md"),
  markdown_copy: (f) => f.startsWith("copy-") && f.endsWith(".md"),
  srt: (f) => f.endsWith(".srt"),
  vtt: (f) => f.endsWith(".vtt"),
  json: (f) => f.endsWith(".json"),
  docx: (f) => f.endsWith(".docx"),
  normalize: (f) => /\.(txt|md|srt|vtt)$/.test(f),
};
export const TARGETS = Object.keys(SEEDS);

const at = process.argv.indexOf("--out");
if (at < 0) {
  console.error("usage: node fuzz/seed-corpus.mjs --out <dir>");
  process.exit(2);
}
const out = path.resolve(process.argv[at + 1]);
const files = readdirSync(fixtures).sort();
for (const [target, wanted] of Object.entries(SEEDS)) {
  const dir = path.join(out, target);
  mkdirSync(dir, { recursive: true });
  const picked = files.filter(wanted);
  for (const f of picked) copyFileSync(path.join(fixtures, f), path.join(dir, f));
  console.log(`${target}: ${picked.length} seeds`);
}