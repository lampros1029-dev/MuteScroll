#!/usr/bin/env node
// Collects the release assets into one folder (lane L7 `package`, ULTRAPLAN 7.4, 7.5):
//   MuteScrollDesktop_<version>_x64-setup.exe   the NSIS installer, renamed without spaces
//   MuteScrollDesktop_<version>_x64-setup.exe.sig   the updater signature, when the keys exist
//   latest.json                                 the GitHub fallback feed (rollout_pct 0), only
//                                               with a .sig: without keys nothing is announced
//   any --extra file                            (runtime zip, THIRD_PARTY_NOTICES.txt, SBOMs)
//   SHA256SUMS                                  "<sha256>  <name>" for every file above
//
// Usage (from apps/desktop):
//   node scripts/release/release-assets.mjs --bundle-dir <target>/release/bundle/nsis --out <dir>
//        --version <x.y.z> --tag <desktop-vx.y.z> [--pub-date <ISO>] [--extra <file>]...
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { RELEASE_REPO, buildLatestJson, installerAssetName, releaseAssetUrl, sha256File, sha256SumsText } from "./lib.mjs";

function parseArgs(argv) {
  const opt = { extra: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    const next = () => argv[++i];
    if (a === "--bundle-dir") opt.bundleDir = next();
    else if (a === "--out") opt.out = next();
    else if (a === "--version") opt.version = next();
    else if (a === "--tag") opt.tag = next();
    else if (a === "--pub-date") opt.pubDate = next();
    else if (a === "--extra") opt.extra.push(next());
    else throw new Error(`unknown argument ${a}`);
  }
  for (const k of ["bundleDir", "out", "version", "tag"]) if (!opt[k]) throw new Error(`--${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)} is required`);
  if (opt.tag !== `desktop-v${opt.version}`) throw new Error(`tag ${opt.tag} does not match version ${opt.version}`);
  return opt;
}

// The newest *-setup.exe in the bundle folder whose name carries the version.
export function findInstaller(bundleDir, version) {
  const setups = readdirSync(bundleDir)
    .filter((n) => n.endsWith("-setup.exe") && n.includes(`_${version}_`))
    .map((n) => path.join(bundleDir, n))
    .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  if (!setups.length) throw new Error(`no *_${version}_*-setup.exe in ${bundleDir}`);
  return setups[0];
}

export async function collectAssets(opt) {
  const out = path.resolve(opt.out);
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  const setup = findInstaller(opt.bundleDir, opt.version);
  const asset = installerAssetName(opt.version);
  copyFileSync(setup, path.join(out, asset));
  const sigFile = `${setup}.sig`;
  let latest = null;
  if (existsSync(sigFile)) {
    copyFileSync(sigFile, path.join(out, `${asset}.sig`));
    latest = buildLatestJson({
      version: opt.version,
      notesUrl: `https://github.com/${RELEASE_REPO}/releases/tag/${opt.tag}`,
      pubDate: opt.pubDate ?? new Date().toISOString(),
      url: releaseAssetUrl(opt.tag, asset),
      signature: readFileSync(sigFile, "utf8"),
      rolloutPct: 0,
    });
    writeFileSync(path.join(out, "latest.json"), `${JSON.stringify(latest, null, 2)}\n`, "utf8");
  }
  for (const file of opt.extra) {
    if (!existsSync(file)) throw new Error(`extra asset missing: ${file}`);
    const name = path.basename(file);
    if (/\s/.test(name)) throw new Error(`asset name has a space: ${name}`);
    copyFileSync(file, path.join(out, name));
  }
  const entries = [];
  for (const name of readdirSync(out).filter((n) => n !== "SHA256SUMS")) {
    entries.push({ name, sha256: await sha256File(path.join(out, name)) });
  }
  writeFileSync(path.join(out, "SHA256SUMS"), sha256SumsText(entries), "ascii");
  return { out, asset, installer: setup, latest, files: entries.map((e) => e.name).sort() };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  collectAssets(parseArgs(process.argv.slice(2)))
    .then((r) => {
      console.log(`assets: ${r.out}`);
      for (const f of r.files) console.log(`  ${f}`);
      console.log(r.latest ? "latest.json written (rollout_pct 0, GitHub fallback copy)" : "latest.json not written: no updater signature (keys not created, D16)");
    })
    .catch((err) => {
      console.error(err.message);
      process.exitCode = 1;
    });
}
