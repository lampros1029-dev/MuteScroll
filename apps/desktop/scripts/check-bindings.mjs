#!/usr/bin/env node
// Compares the hand-written IPC bindings (ui/src/ipc/bindings.ts) with the Rust side (R3-M7).
//
//   node scripts/check-bindings.mjs [--strict] [--json]
//
// Errors (exit code 1):
//   1. a command registered in `generate_handler!` (src-tauri/src/main.rs) that bindings.ts lists in
//      neither COMMANDS nor OPTIONAL_COMMANDS, or a COMMANDS entry that is not registered;
//   2. a registered path `commands::<module>::<fn>` without a `#[tauri::command] pub fn <fn>` in
//      src-tauri/src/commands/<module>.rs;
//   3. a name listed twice (in one list, or in both lists);
//   4. an EVENTS value that no Rust string literal in src-tauri/src carries (nothing emits it);
//   5. a required (no `?`) field of a bindings.ts object type that the Rust struct of the same
//      name does not serialize (renamed or removed on the Rust side). Serde attributes are
//      honoured: `rename`, `rename_all`, `skip`, `skip_serializing`, `flatten`.
// Notes (errors with --strict): OPTIONAL_COMMANDS entries that are not registered (the UI falls
// back for those), optional bindings.ts fields the Rust struct does not send (declared ahead of
// the Rust lanes, or read from a richer result), and Rust fields a bindings.ts type leaves out.
// The vitest contract test (ui/src/ipc/contract.test.ts) covers the screens' call sites; this
// script covers the bindings file itself and runs without node_modules.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const DESKTOP = path.resolve(here, "..");

/**
 * Removes `//` and `/* *\/` comments, keeping string literals (and their line count) intact. In
 * Rust a `'` opens a character (`','`) or a lifetime (`&'a`), never a longer string.
 */
export function stripComments(source, { rust = false } = {}) {
  let out = "";
  let i = 0;
  while (i < source.length) {
    const c = source[i];
    const n = source[i + 1];
    if (rust && (c === "'" || c === "`")) {
      const char = /^'(?:\\[^\n]+?|[^\\'\n])'/u.exec(source.slice(i, i + 14))?.[0] ?? c;
      out += char;
      i += char.length;
    } else if (c === '"' || c === "'" || c === "`") {
      let j = i + 1;
      while (j < source.length && source[j] !== c) j += source[j] === "\\" ? 2 : 1;
      out += source.slice(i, j + 1);
      i = j + 1;
    } else if (c === "/" && n === "/") {
      while (i < source.length && source[i] !== "\n") i += 1;
    } else if (c === "/" && n === "*") {
      const end = source.indexOf("*/", i + 2);
      const stop = end < 0 ? source.length : end + 2;
      out += source.slice(i, stop).replace(/[^\n]/g, "");
      i = stop;
    } else {
      out += c;
      i += 1;
    }
  }
  return out;
}

/** The text between the bracket at `open` and its partner (exclusive), or null. */
function balanced(text, open) {
  const pairs = { "{": "}", "[": "]", "(": ")" };
  const close = pairs[text[open]];
  let depth = 0;
  for (let i = open; i < text.length; i += 1) {
    if (text[i] === '"' || text[i] === "'" || text[i] === "`") {
      const q = text[i];
      i += 1;
      while (i < text.length && text[i] !== q) i += text[i] === "\\" ? 2 : 1;
      continue;
    }
    if (text[i] === text[open]) depth += 1;
    else if (text[i] === close) {
      depth -= 1;
      if (depth === 0) return text.slice(open + 1, i);
    }
  }
  return null;
}

/** Splits on `sep` at bracket depth 0 (`<>` counts too). */
function splitTop(text, sep) {
  const parts = [];
  let depth = 0;
  let current = "";
  for (const ch of text) {
    if ("{[(<".includes(ch)) depth += 1;
    if ("}])>".includes(ch)) depth -= 1;
    if (sep.includes(ch) && depth === 0) {
      parts.push(current);
      current = "";
    } else current += ch;
  }
  parts.push(current);
  return parts.map((p) => p.trim()).filter(Boolean);
}

/** `export const NAME = [ "a", "b" ] as const;` → ["a", "b"]. */
export function tsStringArray(source, name) {
  const clean = stripComments(source);
  const at = clean.search(new RegExp(`export const ${name}\\s*=\\s*\\[`));
  if (at < 0) return null;
  const body = balanced(clean, clean.indexOf("[", at));
  return [...body.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

/** `export const NAME = { key: "value", … } as const;` → values. */
export function tsStringObjectValues(source, name) {
  const clean = stripComments(source);
  const at = clean.search(new RegExp(`export const ${name}\\s*=\\s*\\{`));
  if (at < 0) return null;
  const body = balanced(clean, clean.indexOf("{", at));
  return [...body.matchAll(/:\s*"([^"]+)"/g)].map((m) => m[1]);
}

/**
 * Object types: `export type Name = { … }` and `export type Name = Other & { … }`.
 * Returns Map(name → [{ name, optional }]) for the literal object part.
 */
export function tsObjectTypes(source) {
  const clean = stripComments(source);
  const out = new Map();
  for (const m of clean.matchAll(/export type (\w+)\s*=\s*([^;{]*?)\{/g)) {
    if (/[|]/.test(m[2])) continue; // a union, not an object type
    const open = m.index + m[0].length - 1;
    const body = balanced(clean, open);
    if (body === null) continue;
    const fields = [];
    for (const part of splitTop(body, ";\n,")) {
      const f = /^(?:readonly\s+)?["']?(\w+)["']?(\?)?\s*:/.exec(part);
      if (f) fields.push({ name: f[1], optional: Boolean(f[2]) });
    }
    out.set(m[1], { fields, intersects: m[2].trim().replace(/&\s*$/, "").trim() || null });
  }
  return out;
}

const CASES = {
  lowercase: (s) => s.toLowerCase(),
  UPPERCASE: (s) => s.toUpperCase(),
  camelCase: (s) => s.replace(/_([a-z0-9])/g, (_, c) => c.toUpperCase()),
  PascalCase: (s) => s.replace(/(^|_)([a-z0-9])/g, (_, __, c) => c.toUpperCase()),
  snake_case: (s) => s,
  SCREAMING_SNAKE_CASE: (s) => s.toUpperCase(),
  "kebab-case": (s) => s.replace(/_/g, "-"),
  "SCREAMING-KEBAB-CASE": (s) => s.replace(/_/g, "-").toUpperCase(),
};

/**
 * `struct Name { … }` → Map(name → { fields: [{ name, serialized, skipped, flatten, optional }] }).
 * `serialized` is the JSON key serde writes. Tuple and unit structs are left out.
 */
export function rustStructs(source) {
  const clean = stripComments(source, { rust: true });
  const out = new Map();
  const pattern = /((?:#\[[^\]]*(?:\[[^\]]*\][^\]]*)*\]\s*)*)pub(?:\([^)]*\))?\s+struct\s+(\w+)(?:<[^>{]*>)?\s*(?:where[^{]*)?\{/g;
  for (const m of clean.matchAll(pattern)) {
    const attrs = m[1];
    const renameAll = /rename_all\s*=\s*"([^"]+)"/.exec(attrs)?.[1] ?? "snake_case";
    const convert = CASES[renameAll] ?? ((s) => s);
    const body = balanced(clean, m.index + m[0].length - 1);
    if (body === null) continue;
    const fields = [];
    for (const part of splitTop(body, ",")) {
      const f = /^((?:#\[[^\]]*(?:\[[^\]]*\][^\]]*)*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?(?:r#)?(\w+)\s*:\s*([\s\S]+)$/.exec(part);
      if (!f) continue;
      const fieldAttrs = f[1];
      const rename = /serde\([^)]*\brename\s*=\s*"([^"]+)"/.exec(fieldAttrs)?.[1];
      fields.push({
        name: f[2],
        serialized: rename ?? convert(f[2]),
        skipped: /serde\([^)]*\bskip(_serializing)?\b(?!_serializing_if)/.test(fieldAttrs),
        flatten: /serde\([^)]*\bflatten\b/.test(fieldAttrs),
        optional: /^Option\s*</.test(f[3].trim()),
      });
    }
    if (!out.has(m[2])) out.set(m[2], { fields });
  }
  return out;
}

/** `#[tauri::command] pub (async) fn name(` per file → Set of names. */
export function rustCommandNames(source) {
  const clean = stripComments(source, { rust: true });
  const names = new Set();
  const pattern = /#\[tauri::command[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*pub(?:\([^)]*\))?\s+(?:async\s+)?fn\s+(\w+)/g;
  for (const m of clean.matchAll(pattern)) names.add(m[1]);
  return names;
}

/** `generate_handler![ commands::x::y, … ]` → [{ module, name, path }]. */
export function registeredCommands(mainSource) {
  const clean = stripComments(mainSource, { rust: true });
  const at = clean.search(/generate_handler!\s*\[/);
  if (at < 0) return [];
  const body = balanced(clean, clean.indexOf("[", at));
  return splitTop(body, ",").map((item) => {
    const segments = item.replace(/\s+/g, "").split("::");
    const name = segments.at(-1);
    const module = segments.length >= 3 && segments[0] === "commands" ? segments.slice(1, -1).join("/") : null;
    return { module, name, path: item.replace(/\s+/g, "") };
  });
}

function rsFiles(dir) {
  const out = [];
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    if (statSync(full).isDirectory()) {
      if (entry !== "target" && entry !== "tests") out.push(...rsFiles(full));
    } else if (entry.endsWith(".rs")) out.push(full);
  }
  return out;
}

function duplicates(list) {
  const seen = new Set();
  const dup = new Set();
  for (const x of list) (seen.has(x) ? dup : seen).add(x);
  return [...dup];
}

/**
 * bindings.ts types that are the UI's adapted view of a Rust struct: field → the Rust field
 * `ui/src/ipc/adapters.ts` reads for it. The check requires the Rust struct to send that field
 * and adapters.ts to name it.
 */
export const ADAPTED_FIELDS = {
  ImportItem: { outcome: "verdict", passages: "chunks" },
};

/** Runs every check over the tree rooted at `desktop`. Returns { errors, notes, stats }. */
export function checkBindings(desktop = DESKTOP, { strict = false } = {}) {
  const errors = [];
  const notes = [];
  const bindingsFile = path.join(desktop, "ui/src/ipc/bindings.ts");
  if (!existsSync(bindingsFile)) return { errors: [`${bindingsFile} is missing`], notes, stats: {} };
  const bindings = readFileSync(bindingsFile, "utf8");
  const tauriSrc = path.join(desktop, "src-tauri/src");
  const main = readFileSync(path.join(tauriSrc, "main.rs"), "utf8");

  const commands = tsStringArray(bindings, "COMMANDS") ?? [];
  const optional = tsStringArray(bindings, "OPTIONAL_COMMANDS") ?? [];
  if (!commands.length) errors.push("bindings.ts: COMMANDS not found or empty");
  for (const d of duplicates(commands)) errors.push(`bindings.ts: "${d}" is listed twice in COMMANDS`);
  for (const d of duplicates(optional)) errors.push(`bindings.ts: "${d}" is listed twice in OPTIONAL_COMMANDS`);
  for (const d of commands.filter((c) => optional.includes(c))) errors.push(`bindings.ts: "${d}" is in both COMMANDS and OPTIONAL_COMMANDS`);

  const registered = registeredCommands(main);
  if (!registered.length) errors.push("main.rs: generate_handler![…] not found or empty");
  const registeredNames = registered.map((r) => r.name);
  for (const d of duplicates(registeredNames)) errors.push(`main.rs: "${d}" is registered twice`);
  for (const r of registered) {
    if (!commands.includes(r.name) && !optional.includes(r.name)) {
      errors.push(`main.rs registers "${r.name}" but bindings.ts lists it in neither COMMANDS nor OPTIONAL_COMMANDS`);
    }
    if (!r.module) {
      errors.push(`main.rs: "${r.path}" is not a commands::<module>::<fn> path`);
      continue;
    }
    const candidates = [path.join(tauriSrc, "commands", `${r.module}.rs`), path.join(tauriSrc, "commands", r.module, "mod.rs")];
    const file = candidates.find((f) => existsSync(f));
    if (!file) {
      errors.push(`main.rs registers ${r.path} but src-tauri/src/commands/${r.module}.rs does not exist`);
    } else if (!rustCommandNames(readFileSync(file, "utf8")).has(r.name)) {
      errors.push(`main.rs registers ${r.path} but ${path.relative(desktop, file)} has no #[tauri::command] pub fn ${r.name}`);
    }
  }
  for (const c of commands) {
    if (!registeredNames.includes(c)) errors.push(`bindings.ts COMMANDS lists "${c}" but main.rs does not register it`);
  }
  for (const c of optional) {
    if (!registeredNames.includes(c)) (strict ? errors : notes).push(`bindings.ts OPTIONAL_COMMANDS lists "${c}", which main.rs does not register (the UI falls back)`);
  }

  // Events: every name the UI listens to must appear as a string literal in the app crate.
  const events = tsStringObjectValues(bindings, "EVENTS") ?? [];
  const appLiterals = new Set();
  for (const file of rsFiles(tauriSrc)) {
    for (const m of readFileSync(file, "utf8").matchAll(/"([a-z]+:\/\/[\w-]+)"/g)) appLiterals.add(m[1]);
  }
  for (const e of events) {
    if (!appLiterals.has(e)) errors.push(`bindings.ts EVENTS has "${e}", but no Rust string literal in src-tauri/src carries it`);
  }

  // Object types against the Rust structs of the same name (msd-types api.rs first).
  const structSources = [
    path.join(desktop, "crates/msd-types/src/api.rs"),
    ...rsFiles(path.join(tauriSrc, "commands")),
    ...rsFiles(path.join(desktop, "crates")).filter((f) => !f.endsWith(path.join("msd-types", "src", "api.rs"))),
  ];
  const structs = new Map();
  for (const file of structSources) {
    for (const [name, def] of rustStructs(readFileSync(file, "utf8"))) {
      if (!structs.has(name)) structs.set(name, { ...def, file: path.relative(desktop, file).replace(/\\/g, "/") });
    }
  }
  const tsTypes = tsObjectTypes(bindings);
  const adaptersFile = path.join(desktop, "ui/src/ipc/adapters.ts");
  const adapters = existsSync(adaptersFile) ? readFileSync(adaptersFile, "utf8") : "";
  let compared = 0;
  for (const [name, ts] of tsTypes) {
    const rust = structs.get(name);
    if (!rust) continue;
    compared += 1;
    if (rust.fields.some((f) => f.flatten)) {
      notes.push(`${name}: ${rust.file} flattens a field; only its direct fields are compared`);
    }
    const serialized = new Map(rust.fields.filter((f) => !f.skipped && !f.flatten).map((f) => [f.serialized, f]));
    for (const field of ts.fields) {
      if (serialized.has(field.name) || rust.fields.some((f) => f.flatten)) continue;
      const source = ADAPTED_FIELDS[name]?.[field.name];
      if (source) {
        if (!serialized.has(source)) errors.push(`bindings.ts ${name}.${field.name} is adapted from Rust "${source}", which ${rust.file} struct ${name} no longer sends`);
        else if (!adapters.includes(`"${source}"`)) errors.push(`bindings.ts ${name}.${field.name} is adapted from Rust "${source}", but ui/src/ipc/adapters.ts does not read "${source}"`);
        continue;
      }
      // A required field the Rust struct does not send is drift. An optional one is declared
      // ahead of the Rust lanes or read from a richer result (bindings.ts header), so a note.
      const message = `bindings.ts ${name}.${field.name}${field.optional ? "?" : ""}: ${rust.file} struct ${name} has no serialized field "${field.name}"`;
      (field.optional && !strict ? notes : errors).push(message);
    }
    const tsNames = new Set(ts.fields.map((f) => f.name));
    for (const [key] of serialized) {
      if (!tsNames.has(key)) (strict ? errors : notes).push(`bindings.ts ${name} does not declare Rust field "${key}" (${rust.file})`);
    }
  }
  return {
    errors,
    notes,
    stats: { commands: commands.length, optional: optional.length, registered: registered.length, events: events.length, typesCompared: compared },
  };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const strict = process.argv.includes("--strict");
  const result = checkBindings(DESKTOP, { strict });
  if (process.argv.includes("--json")) {
    console.log(JSON.stringify(result, null, 2));
  } else {
    const s = result.stats;
    console.log(`check-bindings: ${s.commands} commands, ${s.optional} optional, ${s.registered} registered, ${s.events} events, ${s.typesCompared} types compared with Rust structs`);
    for (const n of result.notes) console.log(`note: ${n}`);
    for (const e of result.errors) console.error(`error: ${e}`);
    console.log(result.errors.length ? `check-bindings: ${result.errors.length} error(s)` : "check-bindings: ok");
  }
  process.exit(result.errors.length ? 1 : 0);
}
