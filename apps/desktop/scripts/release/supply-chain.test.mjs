// node --test scripts/release/supply-chain.test.mjs
// deny.toml (cargo-deny, CI) and the release licence gate (lib.mjs) must agree, and the Windows
// dependency graph must pass deny.toml's licence list (the same rule cargo-deny applies).
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ALLOWED_LICENSES, chooseLicenses } from "./lib.mjs";

const DESKTOP = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const deny = readFileSync(path.join(DESKTOP, "deny.toml"), "utf8");

/** The string list of `key = [ … ]` inside `[table]`. */
function tomlList(text, table, key) {
  const start = text.indexOf(`\n[${table}]`);
  assert.ok(start >= 0, `[${table}] in deny.toml`);
  const next = text.indexOf("\n[", start + 1);
  const body = text.slice(start, next < 0 ? undefined : next);
  const m = new RegExp(`\\n${key}\\s*=\\s*\\[([\\s\\S]*?)\\]`).exec(body);
  assert.ok(m, `${table}.${key} in deny.toml`);
  return [...m[1].matchAll(/"([^"]+)"/g)].map((x) => x[1]);
}

test("deny.toml allows only licences the release gate allows", () => {
  const allow = tomlList(deny, "licenses", "allow");
  assert.ok(allow.length > 0);
  for (const id of allow) assert.ok(ALLOWED_LICENSES.has(id), `${id} is in deny.toml but not in ALLOWED_LICENSES`);
  assert.match(deny, /targets = \["x86_64-pc-windows-msvc"\]/);
  assert.match(deny, /unknown-registry = "deny"/);
  assert.match(deny, /unknown-git = "deny"/);
  assert.deepEqual(tomlList(deny, "sources", "allow-registry"), ["https://github.com/rust-lang/crates.io-index"]);
  assert.deepEqual(tomlList(deny, "sources", "allow-git"), []);
});

const hasCargo = spawnSync("cargo", ["--version"], { encoding: "utf8" }).status === 0;

test("every third-party crate of the Windows graph passes deny.toml's licences", { skip: !hasCargo && "cargo not on PATH" }, () => {
  const allow = new Set(tomlList(deny, "licenses", "allow"));
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", "x86_64-pc-windows-msvc"], {
      cwd: DESKTOP,
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    }),
  );
  const inGraph = new Set(metadata.resolve.nodes.map((n) => n.id));
  const failures = [];
  const used = new Set();
  let checked = 0;
  for (const p of metadata.packages) {
    if (!inGraph.has(p.id) || p.source === null) continue; // workspace crates: licenses.private
    assert.match(p.source, /^registry\+https:\/\/github\.com\/rust-lang\/crates\.io-index$/, `${p.name} comes from ${p.source}`);
    checked += 1;
    const chosen = p.license ? chooseLicenses(p.license, allow) : null;
    if (!chosen) failures.push(`${p.name} ${p.version}: ${p.license ?? `license-file ${p.license_file}`}`);
    else chosen.forEach((id) => used.add(id));
  }
  assert.ok(checked > 100, `${checked} crates checked`);
  assert.deepEqual(failures, [], "licences deny.toml does not allow");
  // "matching the tree": every allowed licence is one some crate needs.
  assert.deepEqual([...allow].filter((id) => !used.has(id)), [], "allowed licences no crate relies on");
});
