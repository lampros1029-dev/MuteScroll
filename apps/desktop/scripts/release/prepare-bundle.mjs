#!/usr/bin/env node
// Stages what the installer needs beyond tauri.conf.json and writes a `tauri build --config`
// overlay (lane L7 `package`, ULTRAPLAN 7.1):
//   <stage>/runtime/llama-<tag>/        the llama.cpp runtime, from the pinned zip (SHA-256
//                                       checked against resources/components.toml) or a folder
//   <stage>/bin/mutescroll-desktop-mcp-x86_64-pc-windows-msvc.exe   the MCP bridge (externalBin)
//   <stage>/tauri.release.json          the overlay: runtime + notices resources, externalBin
// and refreshes installer/license/eula.<lang>.txt from resources/legal/eula.<lang>.md.
//
// Usage (from apps/desktop):
//   node scripts/release/prepare-bundle.mjs --stage <dir> --target-dir <cargo target dir>
//        [--runtime-zip <zip> | --runtime-dir <dir>] [--vc-redist-dir <dir>]
//        [--notices <THIRD_PARTY_NOTICES.txt>] [--sign-script <sign.ps1>] [--updater-pubkey <key>]
//        [--require-runtime] [--full-runtime]
// The runtime is trimmed to llama-server.exe and what it loads (lib.mjs isRuntimeFileKept)
// unless --full-runtime is given.
// Without --runtime-*, it looks in $MSD_DATA_ROOT\components (D:\msd-dev-data locally).
import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  BRIDGE_STEM,
  DESKTOP_DIR,
  INSTALLER_LANGUAGES,
  TARGET_TRIPLE,
  buildOverlay,
  findFolderWith,
  isRuntimeFileKept,
  markdownToInstallerText,
  readComponents,
  runtimeComponent,
  sha256File,
  signCommandFor,
} from "./lib.mjs";
import { compareVersions, peFileVersion, peLinkerVersion, vcRuntimeFloor } from "./peimports.mjs";

export function writeInstallerLicenses(desktopDir = DESKTOP_DIR) {
  const written = [];
  for (const { code: lang } of INSTALLER_LANGUAGES) {
    const md = path.join(desktopDir, "resources", "legal", `eula.${lang}.md`);
    const txt = path.join(desktopDir, "installer", "license", `eula.${lang}.txt`);
    const next = markdownToInstallerText(readFileSync(md, "utf8"));
    const prev = existsSync(txt) ? readFileSync(txt, "utf8") : null;
    if (prev !== next) {
      mkdirSync(path.dirname(txt), { recursive: true });
      writeFileSync(txt, next, "utf8");
      written.push(txt);
    }
  }
  return written;
}

function parseArgs(argv) {
  const opt = { requireRuntime: false };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    const next = () => argv[++i];
    if (a === "--stage") opt.stage = next();
    else if (a === "--target-dir") opt.targetDir = next();
    else if (a === "--runtime-zip") opt.runtimeZip = next();
    else if (a === "--runtime-dir") opt.runtimeDir = next();
    else if (a === "--vc-redist-dir") opt.vcRedistDir = next();
    else if (a === "--notices") opt.notices = next();
    else if (a === "--sign-script") opt.signScript = next();
    else if (a === "--updater-pubkey") opt.updaterPubkey = next();
    else if (a === "--require-runtime") opt.requireRuntime = true;
    else if (a === "--full-runtime") opt.fullRuntime = true;
    else throw new Error(`unknown argument ${a}`);
  }
  if (!opt.stage) throw new Error("--stage is required");
  return opt;
}

async function stageRuntime(opt, component, stageRuntimeDir) {
  const exe = component?.executable ?? "llama-server.exe";
  const componentsDir = path.join(process.env.MSD_DATA_ROOT || "D:\\msd-dev-data", "components");
  let zip = opt.runtimeZip ?? null;
  let dir = opt.runtimeDir ?? null;
  if (!zip && !dir && component) {
    // lane L2's downloader keeps the verified zip in components\downloads and unpacks it to install_dir
    const candidateZip = [path.join(componentsDir, "downloads", component.file), path.join(componentsDir, component.file)].find(
      (p) => existsSync(p),
    );
    const candidateDir = path.join(componentsDir, ...String(component.install_dir).split("/"));
    if (candidateZip) zip = candidateZip;
    else if (existsSync(path.join(candidateDir, exe))) dir = candidateDir;
  }
  rmSync(stageRuntimeDir, { recursive: true, force: true });
  mkdirSync(stageRuntimeDir, { recursive: true });
  let verified = "folder (zip hash not checked)";
  if (zip) {
    if (component?.sha256) {
      const actual = await sha256File(zip);
      if (actual !== component.sha256) {
        throw new Error(`runtime zip ${zip}: sha256 ${actual} does not match components.toml ${component.sha256}`);
      }
      verified = `zip sha256 ${actual} matches components.toml`;
    }
    const unpack = `${stageRuntimeDir}.unpack`;
    rmSync(unpack, { recursive: true, force: true });
    mkdirSync(unpack, { recursive: true });
    // Windows' own bsdtar (10 1803+) reads zip files; GNU tar from Git would read "D:" as a host.
    const winTar = path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe");
    execFileSync(existsSync(winTar) ? winTar : "tar", ["-xf", zip, "-C", unpack], { stdio: "inherit" });
    dir = findFolderWith(unpack, exe);
    if (!dir) throw new Error(`no ${exe} inside ${zip}`);
    cpSync(dir, stageRuntimeDir, { recursive: true });
    rmSync(unpack, { recursive: true, force: true });
    // llama.cpp's own licence, fetched by fetch-runtime.mjs next to the zip (CI)
    const license = path.join(path.dirname(zip), "LICENSE-llama.cpp");
    if (existsSync(license)) copyFileSync(license, path.join(stageRuntimeDir, "LICENSE-llama.cpp"));
  } else if (dir) {
    const found = findFolderWith(dir, exe);
    if (!found) throw new Error(`no ${exe} under ${dir}`);
    cpSync(found, stageRuntimeDir, { recursive: true });
  } else {
    rmSync(stageRuntimeDir, { recursive: true, force: true });
    return null;
  }
  let dropped = 0;
  if (!opt.fullRuntime) {
    for (const entry of readdirSync(stageRuntimeDir, { withFileTypes: true })) {
      if (entry.isFile() && !isRuntimeFileKept(entry.name)) {
        rmSync(path.join(stageRuntimeDir, entry.name));
        dropped += 1;
      } else if (entry.isDirectory()) {
        rmSync(path.join(stageRuntimeDir, entry.name), { recursive: true, force: true });
        dropped += 1;
      }
    }
  }
  if (!existsSync(path.join(stageRuntimeDir, exe))) throw new Error(`${exe} missing after staging`);
  const vc = component?.requires_vc_runtime ?? [];
  const missingVc = [];
  for (const dll of vc) {
    if (existsSync(path.join(stageRuntimeDir, dll))) continue;
    const src = opt.vcRedistDir ? path.join(opt.vcRedistDir, dll) : null;
    if (src && existsSync(src)) copyFileSync(src, path.join(stageRuntimeDir, dll));
    else missingVc.push(dll);
  }
  // VC++ DLLs next to llama-server win over the PC's own copy, so an old one (the 14.29 redist a
  // VS 2026 image also carries) crashes it on every PC: at least 14.40, and at least the newest
  // MSVC toolset among the runtime files (runtime-gate.mjs deps applies the same rule).
  const isVc = (n) => vc.some((d) => d.toLowerCase() === n.toLowerCase());
  const vcFloor = vcRuntimeFloor(
    readdirSync(stageRuntimeDir)
      .filter((n) => /\.(exe|dll)$/i.test(n) && !isVc(n))
      .map((n) => peLinkerVersion(readFileSync(path.join(stageRuntimeDir, n)))),
  );
  for (const dll of vc) {
    const staged = path.join(stageRuntimeDir, dll);
    if (!existsSync(staged)) continue;
    const version = peFileVersion(readFileSync(staged));
    if (!version || compareVersions(version, vcFloor) < 0) {
      rmSync(staged);
      throw new Error(
        `${dll} ${version ?? "(no file version)"} from ${opt.vcRedistDir ?? stageRuntimeDir} is older than ${vcFloor}: llama-server would crash at start with it next to it. Pass the newest VC++ redist folder (scripts/release/find-vc-redist.ps1).`,
      );
    }
  }
  return { dir: stageRuntimeDir, verified, missingVc, dropped, vcFloor };
}

function stageBridge(opt, stageBinDir) {
  const targetDir = opt.targetDir ?? process.env.CARGO_TARGET_DIR ?? path.join(DESKTOP_DIR, "target");
  const candidates = [`${BRIDGE_STEM}.exe`, "msd-bridge.exe"].map((n) => path.join(targetDir, "release", n));
  // the newest of the two names (the bin was renamed from msd-bridge to mutescroll-desktop-mcp)
  const source = candidates
    .filter((c) => existsSync(c))
    .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
  if (!source) {
    throw new Error(`bridge not built: none of ${candidates.join(", ")} (run cargo build --release -p msd-bridge)`);
  }
  mkdirSync(stageBinDir, { recursive: true });
  const dest = path.join(stageBinDir, `${BRIDGE_STEM}-${TARGET_TRIPLE}.exe`);
  copyFileSync(source, dest);
  return { source, stem: path.join(stageBinDir, BRIDGE_STEM) };
}

export async function main(argv = process.argv.slice(2)) {
  const opt = parseArgs(argv);
  const stage = path.resolve(opt.stage);
  mkdirSync(stage, { recursive: true });
  const licenses = writeInstallerLicenses();
  const components = readComponents();
  const runtime = runtimeComponent(components);
  const tag = runtime?.version ?? readFileSync(path.join(DESKTOP_DIR, "runtime", "LLAMA_TAG"), "utf8").trim();
  const pinnedTag = readFileSync(path.join(DESKTOP_DIR, "runtime", "LLAMA_TAG"), "utf8").trim();
  if (runtime && runtime.version !== pinnedTag) {
    throw new Error(`components.toml runtime ${runtime.version} != runtime/LLAMA_TAG ${pinnedTag}`);
  }
  const installDir = runtime?.install_dir ?? `runtime/llama-${tag}`;
  const staged = await stageRuntime(opt, runtime, path.join(stage, ...installDir.split("/")));
  if (!staged && opt.requireRuntime) throw new Error("runtime not found and --require-runtime was given");
  // A release must start on a clean PC: llama-server imports these three DLLs (ULTRAPLAN 7.1).
  if (staged?.missingVc.length && opt.requireRuntime) {
    throw new Error(
      `VC++ DLLs missing from the runtime: ${staged.missingVc.join(", ")} (pass --vc-redist-dir with a VS redist folder)`,
    );
  }
  const bridge = stageBridge(opt, path.join(stage, "bin"));
  const notices = opt.notices ? path.resolve(opt.notices) : null;
  if (notices && !existsSync(notices)) console.log(`notices: ${notices} does not exist yet; write it before tauri build`);
  const overlay = buildOverlay({
    runtimeDir: staged?.dir ?? null,
    runtimeInstallDir: installDir,
    bridgeStem: bridge.stem,
    notices,
    signCommand: opt.signScript ? signCommandFor(path.resolve(opt.signScript)) : null,
    updaterPubkey: opt.updaterPubkey || null,
  });
  const overlayPath = path.join(stage, "tauri.release.json");
  writeFileSync(overlayPath, `${JSON.stringify(overlay, null, 2)}\n`, "utf8");
  console.log(`overlay: ${overlayPath}`);
  console.log(
    `runtime: ${staged ? `${staged.dir} (${staged.verified}; ${staged.dropped} files not needed by the server left out)` : "NOT BUNDLED (no runtime found)"}`,
  );
  if (staged?.missingVc.length) {
    console.log(
      `runtime: WARNING VC++ DLLs not bundled: ${staged.missingVc.join(", ")}. This installer needs the Microsoft Visual C++ runtime on the PC; release builds pass --vc-redist-dir --require-runtime.`,
    );
  }
  console.log(`bridge: ${bridge.source}`);
  console.log(`licence texts updated: ${licenses.length ? licenses.join(", ") : "none (already current)"}`);
  return overlayPath;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(err.message);
    process.exitCode = 1;
  });
}
