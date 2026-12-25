#!/usr/bin/env node
// CI only: downloads the llama.cpp runtime zip pinned in resources/components.toml and checks its
// SHA-256 before anything uses it (ULTRAPLAN 7.4). Local builds use the copy lane L2's downloader
// put in D:\msd-dev-data\components instead (prepare-bundle.mjs finds it).
//   node scripts/release/fetch-runtime.mjs --out <dir>
// Prints the zip path on the last line.
import { createWriteStream, existsSync, mkdirSync, renameSync, rmSync } from "node:fs";
import path from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { readComponents, runtimeComponent, sha256File } from "./lib.mjs";

const outIndex = process.argv.indexOf("--out");
if (outIndex < 0) throw new Error("--out <dir> is required");
const outDir = path.resolve(process.argv[outIndex + 1]);
const runtime = runtimeComponent(readComponents());
if (!runtime) throw new Error("resources/components.toml has no runtime component");
mkdirSync(outDir, { recursive: true });
const dest = path.join(outDir, runtime.file);

if (!existsSync(dest) || (await sha256File(dest)) !== runtime.sha256) {
  let lastError = null;
  for (const url of runtime.urls) {
    const part = `${dest}.part`;
    try {
      const res = await fetch(url, { headers: { "User-Agent": "MuteScroll-Desktop-release" } });
      if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
      await pipeline(Readable.fromWeb(res.body), createWriteStream(part));
      const actual = await sha256File(part);
      if (actual !== runtime.sha256) throw new Error(`${url}: sha256 ${actual}, expected ${runtime.sha256}`);
      renameSync(part, dest);
      lastError = null;
      break;
    } catch (err) {
      rmSync(part, { force: true });
      lastError = err;
      console.error(`runtime download failed: ${err.message}`);
    }
  }
  if (lastError) throw lastError;
}
// The release zip has no copy of llama.cpp's MIT licence; fetch it from the same pinned tag so
// prepare-bundle can ship it next to llama-server.exe (and the notices list it).
const blob = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/blob\/([^/]+)\/(.+)$/.exec(runtime.license_url ?? "");
if (blob) {
  const raw = `https://raw.githubusercontent.com/${blob[1]}/${blob[2]}/${blob[3]}`;
  const res = await fetch(raw, { headers: { "User-Agent": "MuteScroll-Desktop-release" } });
  if (!res.ok) throw new Error(`${raw}: HTTP ${res.status}`);
  const { writeFileSync } = await import("node:fs");
  writeFileSync(path.join(outDir, "LICENSE-llama.cpp"), await res.text(), "utf8");
}
console.log(`runtime ${runtime.version}: sha256 ${runtime.sha256} verified`);
console.log(dest);
