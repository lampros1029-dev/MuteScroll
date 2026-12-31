// node --test scripts/check-bindings.test.mjs
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  checkBindings,
  DESKTOP,
  registeredCommands,
  rustCommandNames,
  rustStructs,
  stripComments,
  tsObjectTypes,
  tsStringArray,
} from "./check-bindings.mjs";

test("the real tree passes", () => {
  const result = checkBindings(DESKTOP);
  assert.deepEqual(result.errors, []);
  assert.ok(result.stats.registered > 40, "generate_handler! was parsed");
  assert.ok(result.stats.typesCompared > 10, "bindings types were matched to Rust structs");
});

test("comments never count as list entries", () => {
  const src = `export const OPTIONAL_COMMANDS = [\n  "a",\n  /** the screen ("connect" after a notice) */\n  "b",\n] as const;`;
  assert.deepEqual(tsStringArray(src, "OPTIONAL_COMMANDS"), ["a", "b"]);
  assert.equal(stripComments(`x // "y"\nz`), "x \nz");
});

test("a Rust lifetime does not start a string", () => {
  const fields = (source) => rustStructs(source).get("Row")?.fields.map((f) => f.name);
  const row = `pub struct Row {
    pub ready: bool,
    /// Just started: it waits, and nobody knows.
    pub starting: bool,
  }`;
  assert.deepEqual(fields(`pub type Hook<'a> = dyn Fn() + 'a;\n${row}`), ["ready", "starting"]);
  assert.deepEqual(fields(`fn f<'a,'b>(x: &'a str) { x.split('"'); x.split('\\'') }\n${row}`), ["ready", "starting"]);
});

test("Rust structs honour serde rename, rename_all, skip and Option", () => {
  const structs = rustStructs(`
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Row {
        pub file_name: String,
        #[serde(rename = "kind")]
        pub row_kind: Option<String>,
        #[serde(skip)]
        pub secret: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub note: Option<String>,
        inner: Vec<(u8, u8)>,
    }
    pub struct Unit;
  `);
  const row = structs.get("Row").fields;
  assert.deepEqual(row.map((f) => f.serialized), ["fileName", "kind", "secret", "note", "inner"]);
  assert.equal(row.find((f) => f.name === "secret").skipped, true);
  assert.equal(row.find((f) => f.name === "note").skipped, false, "skip_serializing_if is not skip");
  assert.equal(row.find((f) => f.name === "row_kind").optional, true);
  assert.equal(structs.has("Unit"), false);
});

test("commands, handler paths and object types are parsed", () => {
  assert.deepEqual([...rustCommandNames(`#[tauri::command(async)]\n#[allow(x)]\npub async fn go(app: AppHandle) {}\npub fn not_a_command() {}`)], ["go"]);
  assert.deepEqual(registeredCommands(`tauri::generate_handler![\n commands::a::one,\n // commands::b::gone,\n commands::c::two ]`).map((r) => `${r.module}/${r.name}`), ["a/one", "c/two"]);
  const types = tsObjectTypes(`export type A = { x: string; y?: { z: number }; "q"?: number };\nexport type U = "a" | "b";\nexport type R = A & { extra?: boolean };`);
  assert.deepEqual(types.get("A").fields, [{ name: "x", optional: false }, { name: "y", optional: true }, { name: "q", optional: true }]);
  assert.equal(types.has("U"), false);
  assert.deepEqual(types.get("R").fields, [{ name: "extra", optional: true }]);
});

function tree(files) {
  const base = process.env.MSD_TEST_TMP || os.tmpdir();
  mkdirSync(base, { recursive: true });
  const root = mkdtempSync(path.join(base, "check-bindings-"));
  for (const [rel, text] of Object.entries(files)) {
    const file = path.join(root, rel);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  return root;
}

const GOOD = {
  "ui/src/ipc/bindings.ts": `export type Thing = { id: string; label?: string };\nexport const COMMANDS = ["thing_get"] as const;\nexport const OPTIONAL_COMMANDS = ["thing_new"] as const;\nexport const EVENTS = { done: "thing://done" } as const;\n`,
  "ui/src/ipc/adapters.ts": "",
  "src-tauri/src/main.rs": `fn main() { tauri::Builder::default().invoke_handler(tauri::generate_handler![\n commands::thing::thing_get,\n commands::thing::thing_new,\n]); }\n`,
  "src-tauri/src/commands/thing.rs": `pub const DONE: &str = "thing://done";\n#[tauri::command]\npub fn thing_get(id: String) -> Thing { todo!() }\n#[tauri::command]\npub fn thing_new() {}\n`,
  "crates/msd-types/src/api.rs": `pub struct Thing {\n    pub id: String,\n    pub label: Option<String>,\n}\n`,
};

test("a synthetic tree passes, then each kind of drift fails", () => {
  const roots = [];
  try {
    const ok = tree(GOOD);
    roots.push(ok);
    assert.deepEqual(checkBindings(ok).errors, []);

    const cases = [
      ["unlisted command", { "src-tauri/src/main.rs": GOOD["src-tauri/src/main.rs"].replace("]);", " commands::thing::thing_extra,\n]);") }, /thing_extra/],
      ["missing Rust fn", { "src-tauri/src/commands/thing.rs": GOOD["src-tauri/src/commands/thing.rs"].replace("pub fn thing_new() {}", "pub fn other() {}") }, /no #\[tauri::command\] pub fn thing_new/],
      ["unregistered COMMANDS entry", { "ui/src/ipc/bindings.ts": GOOD["ui/src/ipc/bindings.ts"].replace('["thing_get"]', '["thing_get", "thing_gone"]') }, /thing_gone/],
      ["renamed Rust field", { "crates/msd-types/src/api.rs": "pub struct Thing {\n    pub thing_id: String,\n    pub label: Option<String>,\n}\n" }, /Thing\.id/],
      ["serde rename keeps the wire name", { "crates/msd-types/src/api.rs": '#[serde(rename_all = "camelCase")]\npub struct Thing {\n    pub id: String,\n    pub the_label: Option<String>,\n}\n' }, null],
      ["event nobody emits", { "src-tauri/src/commands/thing.rs": GOOD["src-tauri/src/commands/thing.rs"].replace('"thing://done"', '"thing://finished"') }, /thing:\/\/done/],
      ["name in both lists", { "ui/src/ipc/bindings.ts": GOOD["ui/src/ipc/bindings.ts"].replace('["thing_new"]', '["thing_new", "thing_get"]') }, /both COMMANDS and OPTIONAL_COMMANDS/],
    ];
    for (const [label, change, expected] of cases) {
      const root = tree({ ...GOOD, ...change });
      roots.push(root);
      const { errors } = checkBindings(root);
      if (expected) assert.ok(errors.some((e) => expected.test(e)), `${label}: ${JSON.stringify(errors)}`);
      else assert.deepEqual(errors, [], label);
    }

    const strict = checkBindings(tree({ ...GOOD, "ui/src/ipc/bindings.ts": GOOD["ui/src/ipc/bindings.ts"].replace("label?: string", "label?: string; later?: number") }), { strict: true });
    assert.ok(strict.errors.some((e) => /Thing\.later\?/.test(e)), "--strict fails on optional fields Rust does not send");
  } finally {
    for (const root of roots) rmSync(root, { recursive: true, force: true });
  }
});
