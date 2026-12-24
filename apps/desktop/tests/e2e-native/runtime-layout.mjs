// Lays out the answer runtime and models for a native E2E run.
//
//   real: hard links to a dev components folder (MSD_E2E_COMPONENTS, or MSD_DEV_DATA\components)
//         inside <data root>\components: the pinned llama.cpp build and the real models. Same
//         volume only (hard links); nothing is copied.
//   fake: msd-fake-llama-server.exe (crates/msd-runtime) as the installer's runtime copy next to
//         the app, behind fake-runtime/launcher.exe padded to the pinned llama-server.exe size,
//         every other pinned server file as a zero file of its pinned size, and model files of
//         the manifest's sizes with the `.sha256` sidecars verification leaves, and the
//         `state\runtime-verified.json` marker a verified install of this app version leaves
//         (the app hashes the installer's copy once per version, then checks sizes only). The
//         app's startup checks (marker, sizes, sidecars, `--version`) pass, so it starts the fake
//         server for embeddings and answers. Verify and Repair would report this layout as
//         damaged, which is what they should do.
//   none: nothing (search-only mode; Ask shows the download state).
import { copyFileSync, existsSync, linkSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { closeSync, ftruncateSync, openSync } from "node:fs";
import path from "node:path";
import { DESKTOP } from "./lib.mjs";

/** `[[component]]` tables of resources/components.toml (strings and integers only). */
export function readComponents(text = readFileSync(path.join(DESKTOP, "resources", "components.toml"), "utf8")) {
  const out = [];
  let current = null;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.replace(/\s+#.*$/, "").trim();
    if (line === "[[component]]") {
      current = {};
      out.push(current);
      continue;
    }
    if (line.startsWith("[")) {
      current = null;
      continue;
    }
    const m = /^([\w-]+)\s*=\s*(.+)$/.exec(line);
    if (!m || !current) continue;
    const value = m[2].trim();
    if (/^".*"$/.test(value)) current[m[1]] = value.slice(1, -1);
    else if (/^\d+$/.test(value)) current[m[1]] = Number(value);
    else current[m[1]] = value;
  }
  return out;
}

/** `file("name", size, "sha256")` entries of crates/msd-components/src/server_files.rs. */
export function serverFiles() {
  const src = readFileSync(path.join(DESKTOP, "crates", "msd-components", "src", "server_files.rs"), "utf8");
  return [...src.matchAll(/file\(\s*"([^"]+)"\s*,\s*(\d+)\s*,\s*"([0-9a-f]{64})"\s*\)/g)].map((m) => ({ name: m[1], size: Number(m[2]) }));
}

/** The workspace version (`[workspace.package] version` in Cargo.toml): the app's version. */
export function appVersion(text = readFileSync(path.join(DESKTOP, "Cargo.toml"), "utf8")) {
  const table = text.slice(text.indexOf("[workspace.package]"));
  const m = /\nversion\s*=\s*"([^"]+)"/.exec(table);
  if (!m) throw new Error("Cargo.toml has no [workspace.package] version");
  return m[1];
}

function sizedFile(file, size) {
  mkdirSync(path.dirname(file), { recursive: true });
  const fd = openSync(file, "w");
  try {
    ftruncateSync(fd, size);
  } finally {
    closeSync(fd);
  }
}

function linkTree(from, to) {
  mkdirSync(to, { recursive: true });
  for (const entry of readdirSync(from)) {
    const src = path.join(from, entry);
    const dst = path.join(to, entry);
    if (statSync(src).isDirectory()) linkTree(src, dst);
    else if (!existsSync(dst)) linkSync(src, dst);
  }
}

/**
 * Returns a short description of what was laid out. `appDir` is the folder of the app exe used
 * for the run (the fake runtime goes next to it, so use a copy of the app, not the build folder).
 */
export function layoutRuntime({ mode, appDir, dataRoot, components = process.env.MSD_E2E_COMPONENTS || (process.env.MSD_DEV_DATA ? path.join(process.env.MSD_DEV_DATA, "components") : ""), fakeServer, launcher }) {
  const manifest = readComponents();
  const runtime = manifest.find((c) => c.role === "runtime");
  const models = manifest.filter((c) => c.kind === "model");
  const target = path.join(dataRoot, "components");
  if (mode === "none") return "no runtime and no models (search-only)";
  if (mode === "real") {
    for (const sub of ["runtime", "models"]) {
      const from = path.join(components, sub);
      if (!components || !existsSync(from)) throw new Error(`real mode needs the components folder: set MSD_E2E_COMPONENTS (or MSD_DEV_DATA); ${from || "not set"}`);
      linkTree(from, path.join(target, sub));
    }
    return `hard links to ${components} in ${target}`;
  }
  if (mode !== "fake") throw new Error(`unknown runtime mode ${mode}`);
  if (!fakeServer || !existsSync(fakeServer)) throw new Error(`fake mode needs --fake-server (msd-fake-llama-server.exe): ${fakeServer}`);
  if (!launcher || !existsSync(launcher)) throw new Error(`fake mode needs --launcher (fake-runtime/launcher.exe): ${launcher}`);
  const dir = path.join(appDir, ...runtime.install_dir.split("/"));
  mkdirSync(dir, { recursive: true });
  const files = serverFiles();
  for (const f of files) {
    const file = path.join(dir, f.name);
    if (f.name === runtime.executable) {
      const bytes = readFileSync(launcher);
      if (bytes.length > f.size) throw new Error(`launcher is ${bytes.length} bytes, more than the pinned ${f.size}`);
      // Trailing bytes after the last section are ignored by the loader.
      writeFileSync(file, Buffer.concat([bytes, Buffer.alloc(f.size - bytes.length)]));
    } else {
      sizedFile(file, f.size);
    }
  }
  copyFileSync(fakeServer, path.join(dir, "msd-fake-llama-server.exe"));
  // What a full hash of this copy under this app version leaves (msd-runtime models.rs
  // VerifiedMarker: the app version and the installed folder as the app joins it).
  const state = path.join(dataRoot, "state");
  mkdirSync(state, { recursive: true });
  writeFileSync(path.join(state, "runtime-verified.json"), JSON.stringify({ app_version: appVersion(), dir: path.resolve(dir) }, null, 2));
  for (const m of models) {
    const file = path.join(target, "models", m.file);
    sizedFile(file, m.size);
    writeFileSync(`${file}.sha256`, m.sha256);
  }
  return `fake runtime in ${dir} (${files.length} pinned files), ${models.length} sized model files in ${path.join(target, "models")}`;
}
