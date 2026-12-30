#!/usr/bin/env node
// Puts a signed components.json into the web app, so /desktop/components.json serves it.
//
// The operator signs first, offline, with the manifest key (never the updater key):
//   manifest-sign sign --key <secret key file> components.json
// Then, from the repo root or apps/web:
//   node apps/web/scripts/set-desktop-manifest.mjs <path to components.json>
//   node apps/web/scripts/set-desktop-manifest.mjs --clear
// It reads components.json and components.json.minisig next to it, and never needs the key.
// `src/lib/desktop-manifest.test.ts` then fails if the signature is not from the app's key.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const target = new URL("../src/lib/desktop-manifest-data.ts", import.meta.url);
const arg = process.argv[2];
if (arg === undefined) {
  console.error("usage: node apps/web/scripts/set-desktop-manifest.mjs <components.json> | --clear");
  process.exit(1);
}

const base64 = (file) => JSON.stringify(readFileSync(file).toString("base64"));
const value =
  arg === "--clear" ? "null" : `{\n  json: ${base64(arg)},\n  minisig: ${base64(`${arg}.minisig`)},\n}`;

const source = readFileSync(target, "utf8");
const start = source.indexOf("export const SIGNED_MANIFEST");
const equals = source.indexOf(" = ", start);
writeFileSync(target, `${source.slice(0, equals)} = ${value};\n`, "utf8");
console.log(`wrote ${fileURLToPath(target)}. Now run: npm test --workspace=@mutescroll/web`);
