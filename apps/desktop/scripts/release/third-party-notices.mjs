#!/usr/bin/env node
// Writes THIRD_PARTY_NOTICES.txt for MuteScroll Desktop (ULTRAPLAN 8.4) and gates licences
// against the release allowlist. Works offline:
//   - Rust crates come from cargo's JSON build messages (`--message-format=json`), so the list
//     is exactly what the release build compiled; licences come from each crate's Cargo.toml
//     and licence files in the local registry.
//   - JavaScript packages are the production dependency closure of ui/package.json, read
//     from ui/node_modules.
//   - Models and the runtime come from resources/components.toml.
//
// Usage (from apps/desktop):
//   node scripts/release/third-party-notices.mjs --cargo-artifacts <jsonl> [--cargo-artifacts <jsonl>]
//        [--runtime-dir <dir>] [--out <file>] [--version <x.y.z>]
// Exit code 1 when a package's licence is not on the allowlist (the list is printed).
import { existsSync, readdirSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  ALLOWED_LICENSES,
  DESKTOP_DIR,
  appVersion,
  chooseLicenses,
  parseTomlSubset,
  readComponents,
  sha256Text,
} from "./lib.mjs";

const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-_.][\w.-]*)?$/i;

// Crates whose Cargo.toml has only `license-file`: the reviewed SPDX equivalent.
export const LICENSE_FILE_OVERRIDES = new Map([]);

export function readCargoPackage(manifestPath) {
  const doc = parseTomlSubset(readFileSync(manifestPath, "utf8"));
  const pkg = doc.package ?? {};
  return {
    name: pkg.name,
    version: pkg.version,
    license: typeof pkg.license === "string" ? pkg.license : null,
    licenseFile: typeof pkg["license-file"] === "string" ? pkg["license-file"] : null,
    repository: typeof pkg.repository === "string" ? pkg.repository : null,
    dir: path.dirname(manifestPath),
  };
}

// Cargo JSON messages -> registry packages that produced a lib, bin or proc-macro artifact.
export function cargoPackagesFromMessages(lines) {
  const seen = new Map();
  for (const line of lines) {
    if (!line.trim().startsWith("{")) continue;
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      continue;
    }
    if (msg.reason !== "compiler-artifact") continue;
    const id = String(msg.package_id ?? "");
    if (!id.startsWith("registry+") && !id.startsWith("git+")) continue; // workspace crates are ours
    const kinds = msg.target?.kind ?? [];
    if (kinds.length > 0 && kinds.every((k) => k === "custom-build")) continue;
    if (!seen.has(id)) seen.set(id, msg.manifest_path);
  }
  return [...seen.entries()].map(([id, manifestPath]) => ({ id, manifestPath }));
}

function licenseTexts(dir, extra) {
  const files = [];
  if (existsSync(dir)) {
    for (const name of readdirSync(dir)) {
      if (LICENSE_FILE.test(name)) files.push(path.join(dir, name));
    }
  }
  if (extra) {
    const p = path.join(dir, extra);
    if (existsSync(p) && !files.includes(p)) files.push(p);
  }
  return files
    .sort()
    .map((file) => ({ file: path.basename(file), text: readFileSync(file, "utf8").replace(/\r\n/g, "\n").trim() }))
    .filter((t) => t.text.length > 0);
}

function npmLicense(pkg) {
  if (typeof pkg.license === "string") return pkg.license;
  if (pkg.license && typeof pkg.license.type === "string") return pkg.license.type;
  if (Array.isArray(pkg.licenses)) {
    return pkg.licenses.map((l) => (typeof l === "string" ? l : l.type)).join(" OR ");
  }
  return null;
}

// Node resolution from `fromDir` upwards, like require.resolve for a package folder.
function resolvePackageDir(name, fromDir, stopDir) {
  let dir = fromDir;
  for (;;) {
    const candidate = path.join(dir, "node_modules", ...name.split("/"));
    if (existsSync(path.join(candidate, "package.json"))) return candidate;
    if (path.resolve(dir) === path.resolve(stopDir)) return null;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

// Production closure of ui/package.json: dependencies and installed optionalDependencies.
export function npmPackages(uiDir) {
  const root = JSON.parse(readFileSync(path.join(uiDir, "package.json"), "utf8"));
  const out = new Map();
  const queue = Object.keys(root.dependencies ?? {}).map((name) => ({ name, from: uiDir }));
  while (queue.length > 0) {
    const { name, from } = queue.shift();
    const dir = resolvePackageDir(name, from, uiDir);
    if (!dir || out.has(dir)) continue;
    const pkg = JSON.parse(readFileSync(path.join(dir, "package.json"), "utf8"));
    out.set(dir, {
      name: pkg.name ?? name,
      version: pkg.version ?? "",
      license: npmLicense(pkg),
      repository: typeof pkg.repository === "string" ? pkg.repository : pkg.repository?.url ?? null,
      dir,
    });
    const deps = { ...(pkg.dependencies ?? {}), ...(pkg.optionalDependencies ?? {}) };
    for (const dep of Object.keys(deps)) queue.push({ name: dep, from: dir });
  }
  return [...out.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

export function gate(entries) {
  const problems = [];
  for (const e of entries) {
    const expr = e.license ?? LICENSE_FILE_OVERRIDES.get(`${e.name}@${e.version}`) ?? null;
    if (!expr) {
      problems.push(`${e.kind} ${e.name} ${e.version}: no SPDX licence (license-file: ${e.licenseFile ?? "none"})`);
      continue;
    }
    const chosen = chooseLicenses(expr, ALLOWED_LICENSES);
    if (!chosen) problems.push(`${e.kind} ${e.name} ${e.version}: "${expr}" is not on the allowlist`);
    else e.chosen = chosen;
  }
  return problems;
}

const STATIC_ENTRIES = [
  {
    kind: "installer",
    name: "NSIS (Nullsoft Scriptable Install System)",
    version: "3.13",
    license: "Zlib",
    repository: "https://nsis.sourceforge.io/License",
    note: "The installer and uninstaller are built with NSIS. Portions use the bzip2 and LZMA licences listed at the address above.",
  },
  {
    kind: "installer",
    name: "nsis_tauri_utils",
    version: "0.6.1",
    license: "MIT OR Apache-2.0",
    repository: "https://github.com/tauri-apps/nsis-tauri-utils",
  },
  {
    kind: "installer",
    name: "Microsoft Visual C++ 2015-2022 Redistributable (x64) runtime DLLs",
    version: "",
    license: null,
    repository: "https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files",
    note: "msvcp140.dll, vcruntime140.dll and vcruntime140_1.dll ship next to the answer engine in release builds. Distributed under the Microsoft Visual Studio redistribution terms.",
    noGate: true,
  },
  {
    kind: "installer",
    name: "Microsoft Edge WebView2 Runtime bootstrapper",
    version: "",
    license: null,
    repository: "https://developer.microsoft.com/microsoft-edge/webview2/",
    note: "Runs only when WebView2 is missing. Distributed under Microsoft's terms for the WebView2 Runtime.",
    noGate: true,
  },
];

export function renderNotices({ version, generated, components, crates, npm, statics, runtimeTexts }) {
  const texts = new Map(); // hash -> { n, text, users: [] }
  const ref = (text, user) => {
    const key = sha256Text(text);
    if (!texts.has(key)) texts.set(key, { n: texts.size + 1, text, users: [] });
    const t = texts.get(key);
    t.users.push(user);
    return t.n;
  };
  const lines = [];
  lines.push("MuteScroll Desktop: third-party notices");
  lines.push(`Version ${version}. Generated ${generated} by scripts/release/third-party-notices.mjs.`);
  lines.push("");
  lines.push("MuteScroll Desktop is licensed under the PolyForm Noncommercial License 1.0.0");
  lines.push("(resources/legal/eula.en.md). The components below keep their own licences.");
  lines.push("");

  lines.push(`== Runtime and models (${components.length}) ==`);
  for (const c of components) {
    lines.push(`${c.model_name ?? c.name ?? c.id} ${c.version ?? ""}`.trim());
    lines.push(`  Role: ${c.role}. File: ${c.file}. Licence: ${c.license ?? "unknown"}.`);
    if (c.license_url) lines.push(`  Licence and model card: ${c.license_url}`);
    if (c.notice) lines.push(`  ${c.notice}`);
    for (const u of c.urls ?? []) lines.push(`  Source: ${u}`);
    // licence files shipped inside the runtime folder (llama.cpp, LLVM OpenMP for libomp.dll)
    if (c.role === "runtime") {
      for (const t of runtimeTexts) lines.push(`  Licence file in the runtime folder, ${t.file}: see text ${ref(t.text, `runtime ${t.file}`)}`);
    }
  }
  if (!components.some((c) => c.role === "runtime")) {
    for (const t of runtimeTexts) lines.push(`Runtime licence file ${t.file}: see text ${ref(t.text, `runtime ${t.file}`)}`);
  }
  lines.push("");

  lines.push(`== Installer and Windows components (${statics.length}) ==`);
  for (const s of statics) {
    lines.push(`${s.name} ${s.version}`.trim());
    lines.push(`  Licence: ${s.license ?? "vendor terms"}. ${s.repository}`);
    if (s.note) lines.push(`  ${s.note}`);
  }
  lines.push("");

  const section = (title, list) => {
    lines.push(`== ${title} (${list.length}) ==`);
    for (const e of list) {
      const refs = e.texts.map((t) => ref(t.text, `${e.name} ${e.version} (${t.file})`));
      const where = e.repository ? ` ${e.repository}` : "";
      const textRefs = refs.length ? ` Texts: ${refs.join(", ")}.` : " No licence file in the package.";
      lines.push(`${e.name} ${e.version}: ${e.license ?? "see licence file"}.${textRefs}${where}`);
    }
    lines.push("");
  };
  section("Rust crates", crates);
  section("JavaScript packages in the user interface", npm);

  lines.push("== Licence texts ==");
  for (const t of texts.values()) {
    lines.push("");
    lines.push(`---- Text ${t.n} ----`);
    lines.push(`Used by: ${t.users.join("; ")}`);
    lines.push("");
    lines.push(t.text);
  }
  return `${lines.join("\r\n")}\r\n`;
}

function args(argv) {
  const out = { cargoArtifacts: [], out: null, runtimeDir: null, version: null };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--cargo-artifacts") out.cargoArtifacts.push(argv[++i]);
    else if (a === "--out") out.out = argv[++i];
    else if (a === "--runtime-dir") out.runtimeDir = argv[++i];
    else if (a === "--version") out.version = argv[++i];
    else throw new Error(`unknown argument ${a}`);
  }
  return out;
}

export function main(argv = process.argv.slice(2), desktopDir = DESKTOP_DIR) {
  const opt = args(argv);
  if (opt.cargoArtifacts.length === 0) {
    throw new Error("pass --cargo-artifacts <file> (cargo build --release --message-format=json output)");
  }
  const messages = opt.cargoArtifacts.flatMap((f) => readFileSync(f, "utf8").split(/\r?\n/));
  const crates = cargoPackagesFromMessages(messages)
    .map(({ manifestPath }) => readCargoPackage(manifestPath))
    .map((p) => ({ ...p, kind: "crate", texts: licenseTexts(p.dir, p.licenseFile) }))
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
  const npm = npmPackages(path.join(desktopDir, "ui")).map((p) => ({ ...p, kind: "npm", texts: licenseTexts(p.dir) }));
  const components = readComponents(desktopDir) ?? [];
  const runtimeTexts = opt.runtimeDir ? licenseTexts(opt.runtimeDir) : [];
  const gated = [
    ...crates,
    ...npm,
    ...components.map((c) => ({ kind: "component", name: c.id, version: c.version, license: c.license ?? null })),
    ...STATIC_ENTRIES.filter((s) => !s.noGate),
  ];
  const problems = gate(gated);
  const version = opt.version ?? appVersion(desktopDir);
  const text = renderNotices({
    version,
    generated: new Date().toISOString().slice(0, 10),
    components,
    crates,
    npm,
    statics: STATIC_ENTRIES,
    runtimeTexts,
  });
  if (opt.out) {
    mkdirSync(path.dirname(path.resolve(opt.out)), { recursive: true });
    writeFileSync(opt.out, `\uFEFF${text}`, "utf8");
  }
  console.log(
    `notices: ${crates.length} crates, ${npm.length} npm packages, ${components.length} components; ${problems.length} licence problems`,
  );
  for (const p of problems) console.error(`  ${p}`);
  return problems.length === 0 ? 0 : 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main();
}
