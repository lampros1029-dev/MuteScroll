// Release helpers for MuteScroll Desktop (lane L7 `package`). Pure functions where possible,
// so `node --test scripts/release` covers them without building anything.
import { createHash } from "node:crypto";
import { createReadStream, existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const DESKTOP_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const TARGET_TRIPLE = "x86_64-pc-windows-msvc";
export const BRIDGE_STEM = "mutescroll-desktop-mcp";

/**
 * The installer's languages, in the order of ui/src/languages.ts. `nsis` is the NSIS name
 * (tauri.conf.json `languages`, installer/lang/<nsis>.nsh) and `id` its ${LANG_*} constant.
 */
export const INSTALLER_LANGUAGES = [
  { code: "en", nsis: "English", id: "ENGLISH" },
  { code: "el", nsis: "Greek", id: "GREEK" },
  { code: "es", nsis: "Spanish", id: "SPANISH" },
  { code: "de", nsis: "German", id: "GERMAN" },
  { code: "fr", nsis: "French", id: "FRENCH" },
  { code: "pt", nsis: "PortugueseBR", id: "PORTUGUESEBR" },
];

// ---------------------------------------------------------------------------
// Minimal TOML reader: enough for resources/components.toml and the [package]
// table of published Cargo.toml files (strings, integers, booleans, arrays of
// those, tables and arrays of tables). Not a general TOML parser.
// ---------------------------------------------------------------------------

function stripComment(line) {
  let quote = null;
  for (let i = 0; i < line.length; i += 1) {
    const c = line[i];
    if (quote) {
      if (c === "\\" && quote === '"') i += 1;
      else if (c === quote) quote = null;
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "#") return line.slice(0, i);
  }
  return line;
}

// Splits "a, [b, c], {d = 1}" at the commas that are not inside quotes, brackets or braces.
function splitTopLevel(inner) {
  const items = [];
  let depth = 0;
  let quote = null;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const c = inner[i];
    if (quote) {
      if (c === "\\" && quote === '"') i += 1;
      else if (c === quote) quote = null;
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "[" || c === "{") depth += 1;
    else if (c === "]" || c === "}") depth -= 1;
    else if (c === "," && depth === 0) {
      items.push(inner.slice(start, i));
      start = i + 1;
    }
  }
  items.push(inner.slice(start));
  return items.map((x) => x.trim()).filter(Boolean);
}

function parseValue(raw) {
  const v = raw.trim();
  if (v.startsWith('"""') || v.startsWith("'''")) {
    return v.slice(3, -3);
  }
  if (v.startsWith('"')) return JSON.parse(v);
  if (v.startsWith("'")) return v.slice(1, -1);
  if (v === "true") return true;
  if (v === "false") return false;
  if (v.startsWith("[")) {
    return splitTopLevel(v.slice(1, -1)).map(parseValue);
  }
  if (v.startsWith("{")) {
    const out = {};
    for (const part of splitTopLevel(v.slice(1, -1))) {
      const eq = part.indexOf("=");
      if (eq > 0) out[part.slice(0, eq).trim().replace(/^"|"$/g, "")] = parseValue(part.slice(eq + 1));
    }
    return out;
  }
  if (/^[+-]?\d[\d_]*$/.test(v)) return Number(v.replace(/_/g, ""));
  if (/^[+-]?\d[\d_]*\.\d+$/.test(v)) return Number(v.replace(/_/g, ""));
  return v;
}

function bracketBalance(s) {
  let depth = 0;
  let quote = null;
  for (let i = 0; i < s.length; i += 1) {
    const c = s[i];
    if (quote) {
      if (c === "\\" && quote === '"') i += 1;
      else if (c === quote) quote = null;
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "[" || c === "{") depth += 1;
    else if (c === "]" || c === "}") depth -= 1;
  }
  return depth;
}

export function parseTomlSubset(text) {
  const root = {};
  let table = root;
  const lines = text.replace(/^\uFEFF/, "").split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    let line = stripComment(lines[i]).trim();
    if (!line) continue;
    const arrayHeader = /^\[\[\s*([^\]]+?)\s*\]\]$/.exec(line);
    const tableHeader = /^\[\s*([^\]]+?)\s*\]$/.exec(line);
    if (arrayHeader) {
      const keys = arrayHeader[1].split(".").map((k) => k.trim().replace(/^"|"$/g, ""));
      let parent = root;
      for (const k of keys.slice(0, -1)) {
        parent[k] ??= {};
        parent = Array.isArray(parent[k]) ? parent[k][parent[k].length - 1] : parent[k];
      }
      const last = keys[keys.length - 1];
      parent[last] ??= [];
      table = {};
      parent[last].push(table);
      continue;
    }
    if (tableHeader) {
      const keys = tableHeader[1].split(".").map((k) => k.trim().replace(/^"|"$/g, ""));
      let t = root;
      for (const k of keys) {
        t[k] ??= {};
        t = Array.isArray(t[k]) ? t[k][t[k].length - 1] : t[k];
      }
      table = t;
      continue;
    }
    const eq = line.indexOf("=");
    if (eq < 0) continue;
    const key = line.slice(0, eq).trim().replace(/^"|"$/g, "");
    let value = line.slice(eq + 1).trim();
    if (value.startsWith('"""') || value.startsWith("'''")) {
      const fence = value.slice(0, 3);
      while (!(value.length > 3 && value.endsWith(fence)) && i + 1 < lines.length) {
        i += 1;
        value += `\n${lines[i]}`;
      }
    } else {
      while (bracketBalance(value) > 0 && i + 1 < lines.length) {
        i += 1;
        value += ` ${stripComment(lines[i]).trim()}`;
      }
    }
    table[key] = parseValue(value);
  }
  return root;
}

export function readComponents(desktopDir = DESKTOP_DIR) {
  const file = path.join(desktopDir, "resources", "components.toml");
  if (!existsSync(file)) return null;
  const doc = parseTomlSubset(readFileSync(file, "utf8"));
  return doc.component ?? doc.components ?? [];
}

// App version: tauri.conf.json `version` when set, else the workspace Cargo.toml version.
export function appVersion(desktopDir = DESKTOP_DIR) {
  const conf = JSON.parse(readFileSync(path.join(desktopDir, "src-tauri", "tauri.conf.json"), "utf8"));
  if (typeof conf.version === "string" && !conf.version.endsWith(".json")) return conf.version;
  const ws = parseTomlSubset(readFileSync(path.join(desktopDir, "Cargo.toml"), "utf8"));
  return ws.workspace?.package?.version ?? "0.0.0";
}

export function runtimeComponent(components) {
  return (components ?? []).find((c) => c.role === "runtime" || c.id === "runtime") ?? null;
}

// ---------------------------------------------------------------------------
// SPDX licence expressions and the release allowlist (ULTRAPLAN 8.4)
// ---------------------------------------------------------------------------

export const ALLOWED_LICENSES = new Set([
  "MIT",
  "MIT-0",
  "Apache-2.0",
  "Apache-2.0 WITH LLVM-exception",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "0BSD",
  "ISC",
  "Zlib",
  "MPL-2.0",
  "Unicode-3.0",
  "Unicode-DFS-2016",
  "CC0-1.0",
  "Unlicense",
  "BSL-1.0",
  "CDLA-Permissive-2.0",
  "BlueOak-1.0.0",
  "Python-2.0",
  "PSF-2.0",
  "blessing",
]);

const DENIED = /\b(A?GPL|LGPL|SSPL|CC-BY-NC|PolyForm-Noncommercial|BUSL|Commons-Clause)/i;

function tokenize(expr) {
  return expr
    .replace(/\(/g, " ( ")
    .replace(/\)/g, " ) ")
    .split(/\s+/)
    .filter(Boolean);
}

// Parses "A OR (B AND C WITH X)" into a tree; "/" is the old cargo spelling of OR.
export function parseSpdx(expr) {
  const tokens = tokenize(String(expr).replace(/\s*\/\s*/g, " OR "));
  let pos = 0;
  const peek = () => tokens[pos];
  function primary() {
    const t = tokens[pos];
    pos += 1;
    if (t === "(") {
      const node = orExpr();
      pos += 1; // ")"
      return node;
    }
    let id = t;
    if (peek() === "WITH") {
      pos += 1;
      id = `${t} WITH ${tokens[pos]}`;
      pos += 1;
    }
    return { id };
  }
  function andExpr() {
    let left = primary();
    while (peek() === "AND") {
      pos += 1;
      left = { and: [left, primary()] };
    }
    return left;
  }
  function orExpr() {
    let left = andExpr();
    while (peek() === "OR") {
      pos += 1;
      left = { or: [left, andExpr()] };
    }
    return left;
  }
  return orExpr();
}

// Returns the licences a distributor would rely on, or null when the expression
// cannot be satisfied from the allowlist.
export function chooseLicenses(expr, allowed = ALLOWED_LICENSES) {
  const tree = parseSpdx(expr);
  function walk(node) {
    if (node.id) {
      const id = node.id.replace(/\+$/, "");
      return allowed.has(id) && !DENIED.test(id) ? [id] : null;
    }
    if (node.and) {
      const a = walk(node.and[0]);
      const b = walk(node.and[1]);
      return a && b ? [...a, ...b] : null;
    }
    const a = walk(node.or[0]);
    if (a) return a;
    return walk(node.or[1]);
  }
  return walk(tree);
}

// ---------------------------------------------------------------------------
// Text conversions for the installer
// ---------------------------------------------------------------------------

// NSIS licence page text: UTF-8 with BOM (makensis reads BOM-less files in the
// ANSI code page), CRLF, light Markdown removed so it reads as plain text.
export function markdownToInstallerText(md) {
  const text = md
    .replace(/^\uFEFF/, "")
    .replace(/\r\n/g, "\n")
    .replace(/\*\*\*(.+?)\*\*\*/gs, "$1")
    .replace(/\*\*(.+?)\*\*/gs, "$1")
    .replace(/\[([^\]]+)\]\(#[^)]*\)/g, "$1")
    .replace(/<(https?:\/\/[^>]+)>/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trimEnd();
  return `\uFEFF${text.replace(/\n/g, "\r\n")}\r\n`;
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

export function sha256File(file) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    createReadStream(file)
      .on("data", (chunk) => hash.update(chunk))
      .on("error", reject)
      .on("end", () => resolve(hash.digest("hex")));
  });
}

export function sha256Text(text) {
  return createHash("sha256").update(text).digest("hex");
}

// Finds the folder that holds `exe`, searching `dir` and up to `depth` levels below it.
export function findFolderWith(dir, exe, depth = 3) {
  if (!existsSync(dir) || !statSync(dir).isDirectory()) return null;
  if (existsSync(path.join(dir, exe))) return dir;
  if (depth <= 0) return null;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      const found = findFolderWith(path.join(dir, entry.name), exe, depth - 1);
      if (found) return found;
    }
  }
  return null;
}

// The installer bundles only what llama-server.exe loads (its import tables, checked on the
// b13465 Vulkan build: llama-server-impl, llama, llama-common, mtmd, ggml, ggml-base, libomp,
// and the ggml-cpu-* and ggml-vulkan backends it loads at start), the licence files and the
// VC++ runtime DLLs. The CLI tools, benchmarks and the RPC backend stay out (77 MB -> 57 MB).
export function isRuntimeFileKept(name) {
  const n = name.toLowerCase();
  return (
    n === "llama-server.exe" ||
    /^(llama-server-impl|llama|llama-common|mtmd|ggml|ggml-base|ggml-vulkan|libomp)\.dll$/.test(n) ||
    /^ggml-cpu-[\w-]+\.dll$/.test(n) ||
    /^(msvcp140|vcruntime140|vcruntime140_1)\.dll$/.test(n) ||
    /^licen[cs]e/.test(n)
  );
}

// ---------------------------------------------------------------------------
// tauri build --config overlay (RFC 7396 merge: objects merge, arrays replace)
// ---------------------------------------------------------------------------

const slash = (p) => p.replace(/\\/g, "/");

export function buildOverlay({ runtimeDir, runtimeInstallDir, bridgeStem, notices, signCommand, updaterPubkey }) {
  const resources = {};
  if (runtimeDir) {
    resources[`${slash(runtimeDir).replace(/\/$/, "")}/`] = `${runtimeInstallDir.replace(/\/$/, "")}/`;
  }
  if (notices) {
    resources[slash(notices)] = "resources/legal/THIRD_PARTY_NOTICES.txt";
  }
  const overlay = { bundle: { resources } };
  if (bridgeStem) overlay.bundle.externalBin = [slash(bridgeStem)];
  if (signCommand) overlay.bundle.windows = { signCommand };
  // Only once the operator has created the updater keys (D16): sign updater artifacts and
  // compile the real public key into the app.
  if (updaterPubkey) {
    overlay.bundle.createUpdaterArtifacts = true;
    overlay.plugins = { updater: { pubkey: updaterPubkey } };
  }
  return overlay;
}

// ---------------------------------------------------------------------------
// Release assets and the updater feed (ULTRAPLAN 7.4, 7.5)
// ---------------------------------------------------------------------------

export const RELEASE_REPO = "lampros1029-dev/MuteScroll";
// tauri-plugin-updater 2.14 looks up this key for a 64-bit Windows build (apps/web UPDATER_TARGET)
export const UPDATER_TARGET = "windows-x86_64";

const SEMVER = /^\d+\.\d+\.\d+(-(rc|beta)\.\d+)?$/;

// Release asset name without spaces. Tauri names the file after productName
// ("MuteScroll Desktop_<v>_x64-setup.exe"), and GitHub turns spaces in asset names into dots,
// which would break the URL in latest.json and the names in SHA256SUMS.
export function installerAssetName(version) {
  if (!SEMVER.test(version)) throw new Error(`not a release version: ${version}`);
  return `MuteScrollDesktop_${version}_x64-setup.exe`;
}

export function releaseAssetUrl(tag, asset, repo = RELEASE_REPO) {
  if (!/^desktop-v/.test(tag)) throw new Error(`not a desktop release tag: ${tag}`);
  return `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(asset)}`;
}

// Tauri v2 static update JSON plus our `rollout_pct` (the same shape apps/web serves at
// /desktop/latest.json). The GitHub copy is an asset of an immutable release, so it is always
// written with rollout_pct 0 and never drives a staged rollout (7.5 fallback rule).
export function buildLatestJson({ version, notesUrl, pubDate, url, signature, rolloutPct = 0 }) {
  if (!SEMVER.test(version)) throw new Error(`not a release version: ${version}`);
  if (!/^https:\/\//.test(url)) throw new Error("installer url must be https");
  if (!/^https:\/\//.test(notesUrl)) throw new Error("notes url must be https");
  if (Number.isNaN(Date.parse(pubDate))) throw new Error(`pub_date is not a date: ${pubDate}`);
  const sig = String(signature ?? "").trim();
  if (!sig) throw new Error("updater signature is empty (no .sig file: updater keys missing, D16)");
  if (!Number.isInteger(rolloutPct) || rolloutPct < 0 || rolloutPct > 100) throw new Error("rollout_pct must be 0-100");
  return {
    version,
    notes: notesUrl,
    pub_date: new Date(pubDate).toISOString(),
    platforms: { [UPDATER_TARGET]: { url, signature: sig } },
    rollout_pct: rolloutPct,
  };
}

// SHA256SUMS lines ("<hex>  <name>"), sorted by name, without the sums file itself.
export function sha256SumsText(entries) {
  return `${entries
    .filter((e) => e.name !== "SHA256SUMS")
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
    .map((e) => {
      if (!/^[0-9a-f]{64}$/.test(e.sha256)) throw new Error(`bad sha256 for ${e.name}`);
      if (/\s/.test(e.name)) throw new Error(`asset name has a space: ${e.name}`);
      return `${e.sha256}  ${e.name}`;
    })
    .join("\n")}\n`;
}

// bundle.windows.signCommand in object form, so paths with spaces survive (tauri-utils 2.11).
export function signCommandFor(script) {
  return { cmd: "pwsh", args: ["-NoProfile", "-NonInteractive", "-File", slash(script), "%1"] };
}

// ---------------------------------------------------------------------------
// The NSIS template embedded in the Tauri CLI binary, for the drift check
// ---------------------------------------------------------------------------

export function extractEmbeddedTemplate(buffer) {
  const marker = Buffer.from("Target {{installer_target}}\r\nUnicode {{unicode}}");
  const start = buffer.indexOf(marker);
  if (start < 0) return null;
  const end = buffer.indexOf(0, start);
  return buffer.subarray(start, end < 0 ? undefined : end).toString("utf8");
}

export function tauriCliBinary(desktopDir = DESKTOP_DIR) {
  return path.join(
    desktopDir,
    "ui",
    "node_modules",
    "@tauri-apps",
    "cli-win32-x64-msvc",
    "cli.win32-x64-msvc.node",
  );
}

export function tauriCliVersion(desktopDir = DESKTOP_DIR) {
  const pkg = path.join(desktopDir, "ui", "node_modules", "@tauri-apps", "cli", "package.json");
  return existsSync(pkg) ? JSON.parse(readFileSync(pkg, "utf8")).version : null;
}
