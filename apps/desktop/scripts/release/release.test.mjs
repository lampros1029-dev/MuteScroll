// Tests for the release pipeline (lane L7 `package`). Run from apps/desktop:
//   node --test scripts/release
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  ALLOWED_LICENSES,
  DESKTOP_DIR,
  INSTALLER_LANGUAGES,
  RELEASE_REPO,
  UPDATER_TARGET,
  appVersion,
  buildLatestJson,
  buildOverlay,
  chooseLicenses,
  extractEmbeddedTemplate,
  installerAssetName,
  isRuntimeFileKept,
  markdownToInstallerText,
  parseTomlSubset,
  readComponents,
  releaseAssetUrl,
  runtimeComponent,
  sha256SumsText,
  sha256Text,
  signCommandFor,
  tauriCliBinary,
  tauriCliVersion,
} from "./lib.mjs";
import { main as prepareBundle } from "./prepare-bundle.mjs";
import { collectAssets } from "./release-assets.mjs";
import { cargoPackagesFromMessages, gate, npmPackages, renderNotices } from "./third-party-notices.mjs";

const D = (...p) => path.join(DESKTOP_DIR, ...p);
const read = (...p) => readFileSync(D(...p), "utf8");
const conf = () => JSON.parse(read("src-tauri", "tauri.conf.json"));
const confRel = (p) => path.resolve(D("src-tauri"), p);
// Test scratch: D:\msd-tmp\package on the build PC (lane rule 5), the OS temp folder elsewhere.
const scratch = (name) => {
  const base = existsSync("D:\\msd-tmp") ? path.join("D:\\msd-tmp", "package", "test") : path.join(os.tmpdir(), "msd-release-test");
  const dir = path.join(base, `${name}-${process.pid}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  return dir;
};

// RFC 7396, the merge `tauri build --config` applies.
function mergePatch(target, patch) {
  if (patch === null || typeof patch !== "object" || Array.isArray(patch)) return patch;
  const out = target && typeof target === "object" && !Array.isArray(target) ? { ...target } : {};
  for (const [k, v] of Object.entries(patch)) {
    if (v === null) delete out[k];
    else out[k] = mergePatch(out[k], v);
  }
  return out;
}

function bmpSize(file) {
  const b = readFileSync(file);
  assert.equal(b.toString("ascii", 0, 2), "BM", `${file} is not a BMP`);
  return { width: b.readInt32LE(18), height: Math.abs(b.readInt32LE(22)), bpp: b.readUInt16LE(28) };
}

test("TOML subset reads resources/components.toml", () => {
  const components = readComponents();
  assert.ok(components, "resources/components.toml exists");
  assert.ok(components.length >= 3);
  const runtime = runtimeComponent(components);
  assert.equal(runtime.role, "runtime");
  assert.match(runtime.sha256, /^[0-9a-f]{64}$/);
  assert.ok(Array.isArray(runtime.urls) && runtime.urls[0].startsWith("https://"));
  assert.deepEqual(runtime.requires_vc_runtime, ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]);
  assert.equal(runtime.version, read("runtime", "LLAMA_TAG").trim(), "components.toml and runtime/LLAMA_TAG agree");
  for (const c of components) {
    assert.ok(c.license, `${c.id} has a licence`);
    assert.ok(chooseLicenses(c.license), `${c.id} licence ${c.license} is allowed`);
  }
});

test("TOML subset handles tables, arrays of tables, comments and multi-line arrays", () => {
  const doc = parseTomlSubset(
    [
      "[package]",
      'name = "ring" # comment',
      'license = "Apache-2.0 AND ISC"',
      "[[component]]",
      'id = "a"',
      "urls = [",
      '  "https://x/1", # first',
      '  "https://x/2",',
      "]",
      "size = 1_000",
      "[[component]]",
      "id = 'b'",
      "ok = true",
    ].join("\n"),
  );
  assert.equal(doc.package.name, "ring");
  assert.equal(doc.package.license, "Apache-2.0 AND ISC");
  assert.deepEqual(doc.component[0].urls, ["https://x/1", "https://x/2"]);
  assert.equal(doc.component[0].size, 1000);
  assert.equal(doc.component[1].id, "b");
  assert.equal(doc.component[1].ok, true);
});

test("SPDX expressions are checked against the allowlist", () => {
  assert.deepEqual(chooseLicenses("MIT OR Apache-2.0"), ["MIT"]);
  assert.deepEqual(chooseLicenses("MIT/Apache-2.0"), ["MIT"]);
  assert.deepEqual(chooseLicenses("Apache-2.0 AND ISC"), ["Apache-2.0", "ISC"]);
  assert.deepEqual(chooseLicenses("(MIT OR Apache-2.0) AND Unicode-3.0"), ["MIT", "Unicode-3.0"]);
  assert.deepEqual(chooseLicenses("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"), [
    "Apache-2.0 WITH LLVM-exception",
  ]);
  assert.deepEqual(chooseLicenses("LGPL-2.1-or-later OR MIT"), ["MIT"]);
  assert.equal(chooseLicenses("GPL-3.0-only"), null);
  assert.equal(chooseLicenses("MIT AND GPL-2.0"), null);
  assert.equal(chooseLicenses("PolyForm-Noncommercial-1.0.0"), null);
  assert.equal(chooseLicenses("AGPL-3.0"), null);
  assert.ok(!ALLOWED_LICENSES.has("LGPL-2.1"));
});

test("licence gate reports unknown and denied licences", () => {
  const problems = gate([
    { kind: "crate", name: "ok", version: "1", license: "MIT" },
    { kind: "crate", name: "gpl", version: "1", license: "GPL-3.0" },
    { kind: "crate", name: "nofile", version: "1", license: null, licenseFile: "LICENSE" },
  ]);
  assert.equal(problems.length, 2);
  assert.match(problems[0], /gpl 1/);
  assert.match(problems[1], /nofile 1: no SPDX/);
});

test("cargo messages give registry packages, without workspace crates or build scripts", () => {
  const lines = [
    JSON.stringify({
      reason: "compiler-artifact",
      package_id: "registry+https://github.com/rust-lang/crates.io-index#serde@1.0.228",
      manifest_path: "C:/r/serde-1.0.228/Cargo.toml",
      target: { kind: ["lib"] },
    }),
    JSON.stringify({
      reason: "compiler-artifact",
      package_id: "registry+https://github.com/rust-lang/crates.io-index#ring@0.17.14",
      manifest_path: "C:/r/ring/Cargo.toml",
      target: { kind: ["custom-build"] },
    }),
    JSON.stringify({
      reason: "compiler-artifact",
      package_id: "path+file:///D:/MuteScroll/apps/desktop/crates/msd-types#0.1.0",
      manifest_path: "D:/x/Cargo.toml",
      target: { kind: ["lib"] },
    }),
    JSON.stringify({ reason: "build-finished", success: true }),
    "not json",
  ];
  const pkgs = cargoPackagesFromMessages(lines);
  assert.deepEqual(
    pkgs.map((p) => p.id),
    ["registry+https://github.com/rust-lang/crates.io-index#serde@1.0.228"],
  );
});

test("UI production packages are licensed on the allowlist", { skip: !existsSync(D("ui", "node_modules")) }, () => {
  const pkgs = npmPackages(D("ui"));
  const names = new Set(pkgs.map((p) => p.name));
  for (const n of ["react", "react-dom", "@astryxdesign/core", "@tauri-apps/api"]) assert.ok(names.has(n), n);
  for (const dev of ["vite", "vitest", "typescript", "@tauri-apps/cli", "@playwright/test"]) {
    assert.ok(!names.has(dev), `${dev} is a dev dependency and is not shipped`);
  }
  const problems = gate(pkgs.map((p) => ({ ...p, kind: "npm" })));
  assert.deepEqual(problems, []);
});

test("notices text lists components and de-duplicates licence texts", () => {
  const text = renderNotices({
    version: "1.2.3",
    generated: "2026-12-23",
    components: [
      { id: "embed", role: "embed", file: "e.gguf", license: "Apache-2.0", urls: ["https://h/e"] },
      { id: "rerank", role: "rerank", file: "r.gguf", license: "Apache-2.0", notice: "Copyright 2026 Someone.", urls: [] },
    ],
    crates: [
      { name: "a", version: "1", license: "MIT", texts: [{ file: "LICENSE", text: "same text" }] },
      { name: "b", version: "2", license: "MIT", texts: [{ file: "LICENSE", text: "same text" }] },
    ],
    npm: [],
    statics: [],
    runtimeTexts: [],
  });
  assert.match(text, /Version 1\.2\.3/);
  assert.match(text, /e\.gguf\. Licence: Apache-2\.0/);
  assert.match(text, /r\.gguf\. Licence: Apache-2\.0\.\r?\n  Copyright 2026 Someone\./);
  assert.equal(text.split("---- Text 1 ----").length, 2);
  assert.ok(!text.includes("---- Text 2 ----"));
  assert.match(text, /Used by: a 1 \(LICENSE\); b 2 \(LICENSE\)/);

  // licence files from the runtime folder sit under the runtime entry, not under the last model
  const withRuntime = renderNotices({
    version: "1.2.3",
    generated: "2026-12-23",
    components: [
      { id: "runtime", role: "runtime", name: "Answer engine", version: "b1", file: "r.zip", license: "MIT", urls: [] },
      { id: "chat", role: "chat", file: "c.gguf", license: "Apache-2.0", urls: [] },
    ],
    crates: [],
    npm: [],
    statics: [],
    runtimeTexts: [{ file: "LICENSE-LLVM-OpenMP", text: "openmp text" }],
  });
  const runtimeAt = withRuntime.indexOf("Role: runtime.");
  const fileAt = withRuntime.indexOf("Licence file in the runtime folder, LICENSE-LLVM-OpenMP: see text 1");
  const chatAt = withRuntime.indexOf("Role: chat.");
  assert.ok(runtimeAt > 0 && fileAt > runtimeAt && fileAt < chatAt, withRuntime.slice(0, 600));
  assert.match(withRuntime, /---- Text 1 ----[\s\S]*openmp text/);
});

test("installer languages are the UI languages, in the same order", () => {
  const ui = [...read("ui", "src", "languages.ts").matchAll(/^\s*\{ code: "(\w+)"/gm)].map((m) => m[1]);
  assert.deepEqual(INSTALLER_LANGUAGES.map((l) => l.code), ui);
});

test("installer licence texts are current, UTF-8 with BOM and CRLF", () => {
  for (const { code: lang } of INSTALLER_LANGUAGES) {
    const md = read("resources", "legal", `eula.${lang}.md`);
    const txt = read("installer", "license", `eula.${lang}.txt`);
    assert.equal(txt, markdownToInstallerText(md), `installer/license/eula.${lang}.txt is stale: run prepare-bundle`);
    assert.ok(txt.startsWith("\uFEFF"));
    assert.ok(!/[^\r]\n/.test(txt), "CRLF only");
    assert.ok(!txt.includes("***"));
  }
});

test("every EULA carries the exact PolyForm Noncommercial text from LICENSE", () => {
  const license = read("LICENSE").replace(/\r\n/g, "\n");
  const poly = license.slice(license.indexOf("# PolyForm Noncommercial License 1.0.0"));
  assert.ok(poly.length > 4000);
  for (const { code: lang } of INSTALLER_LANGUAGES) {
    const md = read("resources", "legal", `eula.${lang}.md`).replace(/\r\n/g, "\n");
    assert.ok(md.startsWith("Required Notice: Copyright (c) 2026 Labros Aggelopoulos, trading as MuteScroll"), `${lang} keeps the Required Notice`);
    assert.ok(md.endsWith(poly), `${lang} ends with the official licence text`);
  }
});

const languageFiles = () => INSTALLER_LANGUAGES.map((l) => `installer/lang/${l.nsis}.nsh`);

const nsisFiles = () => ["installer/installer.nsi", "installer/hooks.nsh", ...languageFiles()];

test("NSIS sources: BOM where makensis reads the file in place, none where the bundler adds one", () => {
  const bom = (f) => {
    const buf = readFileSync(D(f));
    return buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf;
  };
  // tauri-bundler 2.13.1 includes hooks.nsh from its own path, so a string outside ASCII needs the BOM there
  assert.ok(bom("installer/hooks.nsh"), "installer/hooks.nsh needs a BOM");
  // it copies the template and the custom language files and writes them with a BOM itself;
  // a second BOM breaks makensis ('Invalid command: "\uFEFF;"', seen on the first build)
  for (const f of ["installer/installer.nsi", ...languageFiles()]) {
    assert.ok(!bom(f), `${f} must not start with a BOM`);
  }
  assert.ok(!readFileSync(D("installer/installer.nsi")).some((b) => b > 0x7f), "template stays ASCII");
});

function langKeys(file) {
  return new Map(
    [...read(...file.split("/")).matchAll(/^LangString (\w+) \$\{LANG_\w+\} "(.*)"$/gm)].map((m) => [m[1], m[2]]),
  );
}

test("every language defines the same strings, including every Tauri key", () => {
  const en = langKeys("installer/lang/English.nsh");
  const tauriKeys = [
    "addOrReinstall", "alreadyInstalled", "alreadyInstalledLong", "appRunning", "noPermissionToCloseApp",
    "appRunningOkKill", "chooseMaintenanceOption", "chooseHowToInstall", "createDesktop", "dontUninstall",
    "dontUninstallDowngrade", "failedToKillApp", "installingWebview2", "newerVersionInstalled", "older",
    "olderOrUnknownVersionInstalled", "silentDowngrades", "unableToUninstall", "uninstallApp",
    "uninstallBeforeInstalling", "unknown", "webview2AbortError", "webview2DownloadError",
    "webview2DownloadSuccess", "webview2Downloading", "webview2InstallError", "webview2InstallSuccess",
    "deleteAppData",
  ];
  for (const k of tauriKeys) assert.ok(en.has(k), `English.nsh defines ${k}`);
  // every $(key) the template and hooks use is defined
  const used = new Set(
    [read("installer", "hooks.nsh"), read("installer", "installer.nsi")].flatMap((t) =>
      [...t.matchAll(/\$\((\w+)\)/g)].map((m) => m[1]),
    ),
  );
  for (const k of used) {
    if (k === "MsdEulaFile" || k.startsWith("^")) continue;
    assert.ok(en.has(k), `$(${k}) is defined`);
  }
  // placeholders survive translation
  const phs = (v) => v.replace(/\$\{MSD_SAFEMODE_\w+\}/, "").match(/\$\{\w+\}|\{\{\w+\}\}|\$\w+|\$\\n/g) ?? [];
  for (const { nsis, id } of INSTALLER_LANGUAGES) {
    const file = `installer/lang/${nsis}.nsh`;
    const strings = langKeys(file);
    assert.deepEqual([...strings.keys()], [...en.keys()], `${file} has the English keys in the same order`);
    // a line with another language's id would overwrite that language
    const ids = new Set([...read(...file.split("/")).matchAll(/\$\{LANG_(\w+)\}/g)].map((m) => m[1]));
    assert.deepEqual([...ids], [id], `${file} uses only \${LANG_${id}}`);
    for (const [k, v] of strings) {
      assert.ok(v.trim(), `${nsis} ${k} is not empty`);
      for (const ph of phs(en.get(k))) assert.ok(v.includes(ph), `${nsis} ${k} keeps ${ph}`);
    }
  }
  assert.match(en.get("deleteAppData"), /^Also delete my libraries and downloaded models \(\$MsdDataSize\)$/);
});

test("the uninstaller removes the safe mode shortcut in every language", () => {
  const hooks = read("installer", "hooks.nsh");
  for (const { code, nsis, id } of INSTALLER_LANGUAGES) {
    const define = `MSD_SAFEMODE_${code.toUpperCase()}`;
    const text = read("installer", "lang", `${nsis}.nsh`);
    // characters Windows does not allow in a file name would leave no shortcut
    assert.match(text, new RegExp(`^!define ${define} "MuteScroll Desktop [^"<>:/\\\\|?*]+"$`, "m"));
    assert.ok(text.includes(`LangString msdSafeModeShortcut \${LANG_${id}} "\${${define}}"`), `${nsis}.nsh uses ${define}`);
    assert.ok(hooks.includes(`Delete "$SMPROGRAMS\\\${${define}}.lnk"`), `hooks.nsh deletes ${define}`);
  }
});

for (const { code, nsis } of INSTALLER_LANGUAGES.filter((l) => l.code !== "en")) {
  test(`installer and licence summary are translated: ${nsis}`, () => {
    const file = `installer/lang/${nsis}.nsh`;
    assert.ok(!read(...file.split("/")).includes("; UNTRANSLATED"), `${file} is still a placeholder`);
    const en = langKeys("installer/lang/English.nsh");
    const left = [...langKeys(file)].filter(([k, v]) => v === en.get(k)).map(([k]) => k);
    assert.deepEqual(left, [], `${file} still has English text`);
    assert.ok(!read(...file.split("/")).includes("(safe mode)"), `${file}: the safe mode shortcut is still English`);
    const summary = (lang) => read("resources", "legal", `eula.${lang}.md`).split("# PolyForm")[0];
    assert.notEqual(summary(code), summary("en"), `resources/legal/eula.${code}.md is still English`);
  });
}

test("installer copy follows the copy rules", () => {
  // user-facing text only: the language files and the EULAs
  const banned = [
    /\bany\s+(public\s+)?(video|audio)?\s*link/i,
    /\bany\s+(LLM|AI|assistant|model|chatbot)s?\b/i,
    /οποιο(ν|σ)?δήποτε/i,
    /youtube|tiktok|vimeo|instagram|facebook|twitch|dailymotion/i,
    /\$\s?\d+([.,]\d+)?\s|€\s?\d|\bprice|\bupgrade|\btrial\b/i,
    /\baward/i,
    /\bgrok\b/i,
  ];
  // the same claims in the other languages; for the app's own text see ui/src/copy/rules/
  banned.push(
    /\bcualquier (enlace|v[ií]deo|IA|asistente|modelo)/i,
    /\b(beliebige|irgendein)[a-z]* (Link|Video|KI|Assistent|Modell)/i,
    /n[’']importe quel(le)?s? (lien|vid[eé]o|IA|assistant|mod[eè]le)/i,
    /\bqualquer (link|v[ií]deo|IA|assistente|modelo)/i,
  );
  const legal = INSTALLER_LANGUAGES.map((l) => `resources/legal/eula.${l.code}.md`);
  for (const f of [...languageFiles(), ...legal]) {
    const text = read(...f.split("/"));
    for (const re of banned) assert.ok(!re.test(text), `${f} matches ${re}`);
  }
});

test("hooks never use PowerShell and guard data deletion with the marker", () => {
  const hooks = read("installer", "hooks.nsh");
  assert.ok(!/(Exec\w*|nsExec::\w+|CreateShortcut|WriteRegStr)[^\n]*(powershell|pwsh)/i.test(hooks));
  for (const m of ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_POSTINSTALL", "NSIS_HOOK_PREUNINSTALL", "NSIS_HOOK_POSTUNINSTALL"]) {
    assert.match(hooks, new RegExp(`!macro ${m}\\b`));
  }
  assert.match(hooks, /--unregister-assistants/);
  assert.match(hooks, /!define MSD_DATA_MARKER "\.mutescroll-desktop-data"/);
  const del = hooks.slice(hooks.indexOf("Function un.MsdDeleteMarkedFolder"));
  const rmdir = del.indexOf('RMDir /r "$R9"');
  assert.ok(rmdir > 0);
  assert.ok(del.indexOf("${IfNot} ${FileExists} \"$R9\\${MSD_DATA_MARKER}\"") < rmdir, "marker check before RMDir");
  assert.ok(del.indexOf("$R9 == $PROFILE") < rmdir, "profile guard before RMDir");
  // the data is only deleted when the box is ticked or /DELETEAPPDATA was passed
  const post = hooks.slice(hooks.indexOf("!macro NSIS_HOOK_POSTUNINSTALL"));
  assert.ok(post.indexOf("$DeleteAppDataCheckboxState = 1") < post.indexOf("Call un.MsdDeleteMarkedFolder"));
  // the uninstaller finds the install language instead of asking for one
  assert.match(hooks, /WriteRegStr HKCU "\$\{MANUPRODUCTKEY\}" "Installer Language" \$LANGUAGE/);
  assert.match(post, /DeleteRegKey HKCU "\$\{MANUPRODUCTKEY\}"/);
  // ends the three executables named in the lane brief
  for (const exe of ["MAINBINARYNAME", "MSD_RUNTIME_EXE", "MSD_BRIDGE_EXE"]) assert.match(hooks, new RegExp(exe));
});

test("the app is asked to quit by itself before the Restart Manager ends it", () => {
  const hooks = read("installer", "hooks.nsh");
  const fn = (name) => {
    const at = hooks.indexOf(`Function \${UN}${name}`);
    assert.ok(at > 0, `${name} exists`);
    return hooks.slice(at, hooks.indexOf("FunctionEnd", at));
  };
  assert.match(hooks, /!define MSD_QUIT_ARGS "--quit-running"/);
  // "is it running?" opens a fresh Restart Manager session every time. Polling one session kept
  // reporting the app after it had exited, and the loop counter shared a register with RmGetList's
  // reboot-reasons output, so the silent uninstaller hung (24 Dec 2026).
  const running = fn("MsdImageRunning");
  const start = running.indexOf("RestartManager_StartSession");
  const list = running.indexOf("RSTRTMGR::RmGetList");
  const endSession = running.indexOf("RestartManager_EndSession");
  assert.ok(start > 0 && list > start && endSession > list, "start, list, end in one call");
  assert.equal([...hooks.matchAll(/RSTRTMGR::RmGetList/g)].length, 1, "RmGetList only inside MsdImageRunning");
  const close = fn("MsdCloseImage");
  const check = close.indexOf("Call ${UN}MsdImageRunning");
  const abort = close.indexOf('Abort "$R8"');
  const quit = close.indexOf("nsExec::Exec /TIMEOUT=${MSD_QUIT_TIMEOUT_MS} '\"$R9\" $MsdQuitArgs'");
  const shutdown = close.indexOf("RSTRTMGR::RmShutdown");
  assert.ok(check > 0 && quit > check, "the app is only started with --quit-running while a copy of it runs");
  assert.ok(abort > check && abort < quit, "Cancel on the prompt aborts before anything is closed");
  assert.ok(shutdown > quit, "the Restart Manager runs after the graceful quit");
  // the wait is bounded: its counter is a register no call in the loop writes
  const loop = close.slice(close.indexOf("${Do}", quit), close.indexOf("${LoopUntil}", quit) + 60);
  assert.match(loop, /IntOp \$R7 \$R7 \+ 500/);
  assert.match(loop, /\$\{LoopUntil\} \$R7 >= \$\{MSD_QUIT_TIMEOUT_MS\}/);
  assert.ok(!/\$R7/.test(running), "MsdImageRunning never touches the loop counter");
  // only the app gets the quit arguments, and they are cleared right after
  for (const hook of ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"]) {
    const body = hooks.slice(hooks.indexOf(`!macro ${hook}`), hooks.indexOf("!macroend", hooks.indexOf(`!macro ${hook}`)));
    const set = body.indexOf('StrCpy $MsdQuitArgs "${MSD_QUIT_ARGS}"');
    const call = body.indexOf("MsdCloseImage", set);
    const clear = body.indexOf('StrCpy $MsdQuitArgs ""', call);
    assert.ok(set >= 0 && call > set && clear > call, `${hook} sets, uses and clears the quit arguments`);
    assert.ok(body.slice(set, call).includes("${MAINBINARYNAME}.exe"), `${hook} passes them for the app only`);
  }
});

test("custom template differs from the Tauri 2.13.1 template only in the MSD hunks", () => {
  const upstream = read("installer", "upstream", "installer.tauri-2.13.1.nsi").split("\r\n");
  const ours = read("installer", "installer.nsi").split("\r\n");
  const ourSet = new Map();
  for (const l of ours) ourSet.set(l, (ourSet.get(l) ?? 0) + 1);
  const removed = [];
  for (const l of upstream) {
    const n = ourSet.get(l) ?? 0;
    if (n > 0) ourSet.set(l, n - 1);
    else removed.push(l.trim());
  }
  // welcome page, the single-file licence page, the directory page, and the default INSTDIR
  assert.deepEqual(removed, [
    "!insertmacro MUI_PAGE_WELCOME",
    "; 2. License Page (if defined)",
    '!if "${LICENSE}" != ""',
    '!insertmacro MUI_PAGE_LICENSE "${LICENSE}"',
    "!insertmacro MUI_PAGE_DIRECTORY",
    "!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive",
    "!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive",
    'StrCpy $INSTDIR "$LOCALAPPDATA\\${PRODUCTNAME}"',
  ]);
  const added = [...ourSet.entries()].filter(([, n]) => n > 0).map(([l]) => l.trim());
  for (const a of added) {
    assert.ok(
      a === "" ||
        a.startsWith(";") ||
        /MSD|Msd|MUI_HEADERIMAGE_RIGHT|MUI_CUSTOMFUNCTION_|SkipIfPassive|!endif|MUI_PAGE_LICENSE "\$\(MsdEulaFile\)"/.test(a),
      `unexpected added line: ${a}`,
    );
  }
  assert.ok(ours.includes('      StrCpy $INSTDIR "$LOCALAPPDATA\\Programs\\${MSD_INSTALL_DIRNAME}"'));
});

test(
  "upstream template copy matches the template inside the installed Tauri CLI",
  { skip: !existsSync(tauriCliBinary()) },
  () => {
    assert.equal(tauriCliVersion(), "2.13.1", "bumping @tauri-apps/cli needs a template re-sync");
    const embedded = extractEmbeddedTemplate(readFileSync(tauriCliBinary()));
    assert.ok(embedded, "template found in the CLI binary");
    assert.equal(embedded, read("installer", "upstream", "installer.tauri-2.13.1.nsi"));
  },
);

test("bundle config: per-user NSIS, six languages, branded art, no updater artifacts", () => {
  const c = conf();
  const b = c.bundle;
  assert.deepEqual(b.targets, ["nsis"]);
  assert.equal(b.createUpdaterArtifacts, false, "off in the base config: a local build has no private key; the release overlay turns it on");
  assert.equal(b.externalBin, undefined, "externalBin only in the release overlay, else every cargo build needs the bridge");
  assert.equal(b.windows.webviewInstallMode.type, "embedBootstrapper");
  const n = b.windows.nsis;
  assert.equal(n.installMode, "currentUser");
  assert.deepEqual(n.languages, INSTALLER_LANGUAGES.map((l) => l.nsis));
  assert.deepEqual(
    n.customLanguageFiles,
    Object.fromEntries(INSTALLER_LANGUAGES.map((l) => [l.nsis, `../installer/lang/${l.nsis}.nsh`])),
  );
  for (const { code, id } of INSTALLER_LANGUAGES) {
    const line = `LicenseLangString MsdEulaFile \${LANG_${id}} "\${TAURIDIR}\\..\\installer\\license\\eula.${code}.txt"`;
    assert.ok(read("installer", "installer.nsi").includes(line), `installer.nsi shows eula.${code}.txt`);
  }
  assert.equal(n.uninstallerIcon, n.installerIcon, "the uninstaller and its language prompt carry the app icon");
  for (const p of [n.template, n.installerHooks, n.installerIcon, n.uninstallerIcon, n.headerImage, n.sidebarImage, ...Object.values(n.customLanguageFiles)]) {
    assert.ok(existsSync(confRel(p)), `${p} exists`);
  }
  for (const src of Object.keys(b.resources)) assert.ok(existsSync(confRel(src)), `resource ${src} exists`);
  assert.deepEqual(bmpSize(confRel(n.headerImage)), { width: 150, height: 57, bpp: 24 });
  assert.deepEqual(bmpSize(confRel(n.sidebarImage)), { width: 164, height: 314, bpp: 24 });
  for (const [pct, s] of [[150, 1.5], [200, 2]]) {
    assert.deepEqual(bmpSize(D("installer", "art", `header-${pct}.bmp`)), { width: 150 * s, height: Math.round(57 * s), bpp: 24 });
    assert.deepEqual(bmpSize(D("installer", "art", `sidebar-${pct}.bmp`)), { width: 164 * s, height: Math.round(314 * s), bpp: 24 });
  }
});

test("updater: mutescroll.xyz first, GitHub fallback, signed versions, the operator's key", () => {
  const u = conf().plugins.updater;
  assert.deepEqual(u.endpoints, [
    "https://mutescroll.xyz/desktop/latest.json",
    "https://github.com/lampros1029-dev/MuteScroll/releases/latest/download/latest.json",
  ]);
  assert.equal(u.requireSignedVersion, true);
  assert.equal(u.windows.installMode, "passive");
  // The public half only: base64 of a minisign .pub file whose key line starts with RW (D16).
  const pub = Buffer.from(u.pubkey, "base64").toString("utf8");
  assert.match(pub, /^untrusted comment: minisign public key: [0-9A-F]{16}\nRW[A-Za-z0-9+/=]{54}\n?$/);
  const slot = /PUBLIC_KEY_SLOT: &str = "(RW[A-Za-z0-9+/=]{54})"/.exec(readFileSync(D("src-tauri", "src", "manifest.rs"), "utf8"))?.[1];
  assert.ok(slot, "the manifest key is in its slot");
  assert.ok(!pub.includes(slot), "the updater and manifest keys are two different keys");
});

test("release overlay adds the runtime, notices and bridge without dropping base resources", () => {
  const overlay = buildOverlay({
    runtimeDir: "D:\\stage\\runtime\\llama-b13465",
    runtimeInstallDir: "runtime/llama-b13465",
    bridgeStem: "D:\\stage\\bin\\mutescroll-desktop-mcp",
    notices: "D:\\stage\\THIRD_PARTY_NOTICES.txt",
  });
  assert.deepEqual(overlay, {
    bundle: {
      resources: {
        "D:/stage/runtime/llama-b13465/": "runtime/llama-b13465/",
        "D:/stage/THIRD_PARTY_NOTICES.txt": "resources/legal/THIRD_PARTY_NOTICES.txt",
      },
      externalBin: ["D:/stage/bin/mutescroll-desktop-mcp"],
    },
  });
  const merged = mergePatch(conf(), overlay);
  assert.equal(merged.bundle.resources["../resources/"], "resources/");
  assert.equal(merged.bundle.resources["D:/stage/runtime/llama-b13465/"], "runtime/llama-b13465/");
  assert.equal(merged.bundle.windows.nsis.installMode, "currentUser");
  const signed = mergePatch(conf(), buildOverlay({ runtimeInstallDir: "runtime/x", signCommand: signCommandFor("C:\\a b\\sign.ps1") }));
  assert.deepEqual(signed.bundle.windows.signCommand, {
    cmd: "pwsh",
    args: ["-NoProfile", "-NonInteractive", "-File", "C:/a b/sign.ps1", "%1"],
  });
  assert.equal(signed.bundle.windows.nsis.installMode, "currentUser");
  assert.equal(signed.bundle.createUpdaterArtifacts, false, "no updater artifacts without a key");
  const keyed = mergePatch(conf(), buildOverlay({ runtimeInstallDir: "runtime/x", updaterPubkey: "RWQkey" }));
  assert.equal(keyed.bundle.createUpdaterArtifacts, true);
  assert.equal(keyed.plugins.updater.pubkey, "RWQkey");
  assert.equal(keyed.plugins.updater.endpoints.length, 2, "endpoints kept");
});

test("the bundled runtime keeps llama-server and what it loads", () => {
  for (const keep of ["llama-server.exe", "llama-server-impl.dll", "llama.dll", "llama-common.dll", "mtmd.dll", "ggml.dll",
    "ggml-base.dll", "ggml-vulkan.dll", "ggml-cpu-haswell.dll", "ggml-cpu-x64.dll", "ggml-cpu-sse42.dll", "libomp.dll",
    "LICENSE-LLVM-OpenMP", "vcruntime140_1.dll", "MSVCP140.dll"]) {
    assert.ok(isRuntimeFileKept(keep), keep);
  }
  for (const drop of ["llama-cli.exe", "llama-bench.exe", "llama-bench-impl.dll", "ggml-rpc.dll", "ggml-rpc-server.exe",
    "llama-quantize.exe", "llama.exe", "llama-tts.exe"]) {
    assert.ok(!isRuntimeFileKept(drop), drop);
  }
});

test("a release bundle refuses a runtime without the VC++ DLLs", async () => {
  const base = existsSync("D:\\msd-tmp") ? "D:\\msd-tmp\\final" : os.tmpdir();
  const root = path.join(base, `vc-gate-${process.pid}`);
  rmSync(root, { recursive: true, force: true });
  const runtime = path.join(root, "rt");
  const target = path.join(root, "target");
  const redist = path.join(root, "redist");
  for (const dir of [runtime, path.join(target, "release"), redist]) mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(runtime, "llama-server.exe"), "MZ");
  writeFileSync(path.join(target, "release", "mutescroll-desktop-mcp.exe"), "MZ");
  const args = ["--stage", path.join(root, "stage"), "--target-dir", target, "--runtime-dir", runtime];
  const quiet = console.log;
  console.log = () => {};
  // A file with a VS_FIXEDFILEINFO of this version, and a PE header with this linker version.
  const versioned = (version) => {
    const [a, b, c, d] = version.split(".").map(Number);
    const buf = Buffer.alloc(0x80);
    buf.write("MZ", 0, "latin1");
    buf.writeUInt32LE(0xfeef04bd, 0x40);
    buf.writeUInt32LE(((a << 16) | b) >>> 0, 0x48);
    buf.writeUInt32LE(((c << 16) | d) >>> 0, 0x4c);
    return buf;
  };
  const linkedWith = (major, minor) => {
    const buf = Buffer.alloc(0x80);
    buf.write("MZ", 0, "latin1");
    buf.writeUInt32LE(0x40, 0x3c);
    buf.write("PE\0\0", 0x40, "latin1");
    buf[0x40 + 26] = major;
    buf[0x40 + 27] = minor;
    return buf;
  };
  const redistOf = (version) => {
    for (const dll of ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]) writeFileSync(path.join(redist, dll), versioned(version));
  };
  try {
    await assert.rejects(prepareBundle([...args, "--require-runtime"]), /VC\+\+ DLLs missing/);
    // The 14.29 redist a VS 2026 image also carries crashes llama-server (0xC0000005).
    redistOf("14.29.30157.0");
    await assert.rejects(prepareBundle([...args, "--require-runtime", "--vc-redist-dir", redist]), /14\.29\.30157\.0 .* older than 14\.40/);
    // A runtime file linked by MSVC 14.52 raises the floor to that toolset.
    writeFileSync(path.join(runtime, "ggml-vulkan.dll"), linkedWith(14, 52));
    redistOf("14.44.35211.0");
    await assert.rejects(prepareBundle([...args, "--require-runtime", "--vc-redist-dir", redist]), /older than 14\.52/);
    redistOf("14.52.37029.0");
    await prepareBundle([...args, "--require-runtime", "--vc-redist-dir", redist]);
    const staged = readdirSync(path.join(root, "stage", "runtime"), { withFileTypes: true }).find((e) => e.isDirectory());
    for (const dll of ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]) {
      assert.ok(existsSync(path.join(root, "stage", "runtime", staged.name, dll)), dll);
    }
    // A local build without a redist folder still bundles, with a warning.
    await prepareBundle(args);
  } finally {
    console.log = quiet;
    rmSync(root, { recursive: true, force: true });
  }
});

test("release asset names have no spaces and point at the tagged GitHub release", () => {
  assert.equal(installerAssetName("1.0.0"), "MuteScrollDesktop_1.0.0_x64-setup.exe");
  assert.equal(installerAssetName("1.0.0-rc.1"), "MuteScrollDesktop_1.0.0-rc.1_x64-setup.exe");
  assert.throws(() => installerAssetName("v1.0.0"));
  assert.throws(() => installerAssetName("1.0"));
  assert.equal(
    releaseAssetUrl("desktop-v1.0.0", "MuteScrollDesktop_1.0.0_x64-setup.exe"),
    `https://github.com/${RELEASE_REPO}/releases/download/desktop-v1.0.0/MuteScrollDesktop_1.0.0_x64-setup.exe`,
  );
  assert.throws(() => releaseAssetUrl("v1.0.0", "x.exe"), /desktop release tag/);
  // the updater's GitHub endpoint and the asset URLs name the same repository
  assert.ok(conf().plugins.updater.endpoints[1].startsWith(`https://github.com/${RELEASE_REPO}/releases/`));
});

test("latest.json has the Tauri v2 shape the web feed serves, and the GitHub copy never rolls out", () => {
  const doc = buildLatestJson({
    version: "1.0.0",
    notesUrl: "https://github.com/x/y/releases/tag/desktop-v1.0.0",
    pubDate: "2027-01-10T12:00:00Z",
    url: "https://github.com/x/y/releases/download/desktop-v1.0.0/MuteScrollDesktop_1.0.0_x64-setup.exe",
    signature: "dW50cnVzdGVkIGNvbW1lbnQ=\n",
  });
  assert.deepEqual(Object.keys(doc), ["version", "notes", "pub_date", "platforms", "rollout_pct"]);
  assert.equal(UPDATER_TARGET, "windows-x86_64");
  assert.deepEqual(Object.keys(doc.platforms), ["windows-x86_64"]);
  assert.equal(doc.platforms[UPDATER_TARGET].signature, "dW50cnVzdGVkIGNvbW1lbnQ=", "signature trimmed");
  assert.equal(doc.pub_date, "2027-01-10T12:00:00.000Z");
  assert.equal(doc.rollout_pct, 0, "the GitHub copy defaults to rollout 0 (7.5)");
  // the same field names as apps/web/src/lib/desktop-release.ts (TauriLatestJson)
  const web = readFileSync(path.join(DESKTOP_DIR, "..", "web", "src", "lib", "desktop-release.ts"), "utf8");
  const iface = web.slice(web.indexOf("export interface TauriLatestJson"), web.indexOf("}", web.indexOf("readonly rollout_pct")));
  for (const field of ["version", "notes", "pub_date", "platforms", "rollout_pct"]) assert.match(iface, new RegExp(`readonly ${field}:`));
  assert.match(web, /UPDATER_TARGET = "windows-x86_64"/);
  const base = { version: "1.0.0", notesUrl: "https://n", pubDate: "2027-01-10", url: "https://u", signature: "s" };
  assert.throws(() => buildLatestJson({ ...base, signature: " " }), /signature is empty/);
  assert.throws(() => buildLatestJson({ ...base, url: "http://u" }), /https/);
  assert.throws(() => buildLatestJson({ ...base, rolloutPct: 101 }), /rollout_pct/);
  assert.throws(() => buildLatestJson({ ...base, pubDate: "soon" }), /pub_date/);
});

test("SHA256SUMS lists every asset once, sorted, and refuses names with spaces", () => {
  const a = "a".repeat(64);
  const b = "b".repeat(64);
  assert.equal(
    sha256SumsText([{ name: "z.zip", sha256: a }, { name: "SHA256SUMS", sha256: b }, { name: "MuteScrollDesktop_1.0.0_x64-setup.exe", sha256: b }]),
    `${b}  MuteScrollDesktop_1.0.0_x64-setup.exe\n${a}  z.zip\n`,
  );
  assert.throws(() => sha256SumsText([{ name: "MuteScroll Desktop.exe", sha256: a }]), /space/);
  assert.throws(() => sha256SumsText([{ name: "x", sha256: "nothex" }]), /bad sha256/);
});

test("release assets: renamed installer, signature, latest.json only with a signature, checked sums", async () => {
  const dir = scratch("assets");
  const bundle = path.join(dir, "nsis");
  mkdirSync(bundle);
  writeFileSync(path.join(bundle, "MuteScroll Desktop_1.2.3_x64-setup.exe"), "installer bytes");
  writeFileSync(path.join(bundle, "MuteScroll Desktop_1.2.2_x64-setup.exe"), "older build");
  const notices = path.join(dir, "THIRD_PARTY_NOTICES.txt");
  writeFileSync(notices, "notices");

  // no updater keys (D16): installer and extras, no latest.json
  const unsigned = await collectAssets({ bundleDir: bundle, out: path.join(dir, "out1"), version: "1.2.3", tag: "desktop-v1.2.3", extra: [notices] });
  assert.deepEqual(unsigned.files, ["MuteScrollDesktop_1.2.3_x64-setup.exe", "THIRD_PARTY_NOTICES.txt"]);
  assert.equal(unsigned.latest, null);
  assert.ok(!existsSync(path.join(dir, "out1", "latest.json")));
  const sums = readFileSync(path.join(dir, "out1", "SHA256SUMS"), "utf8");
  assert.ok(sums.includes(`${sha256Text("installer bytes")}  MuteScrollDesktop_1.2.3_x64-setup.exe`));
  assert.ok(sums.includes(`${sha256Text("notices")}  THIRD_PARTY_NOTICES.txt`));

  // with the updater signature: .sig and latest.json pointing at the renamed asset
  writeFileSync(path.join(bundle, "MuteScroll Desktop_1.2.3_x64-setup.exe.sig"), "c2lnbmF0dXJl\n");
  const signed = await collectAssets({
    bundleDir: bundle, out: path.join(dir, "out2"), version: "1.2.3", tag: "desktop-v1.2.3", pubDate: "2027-02-01T00:00:00Z", extra: [],
  });
  assert.deepEqual(signed.files, ["MuteScrollDesktop_1.2.3_x64-setup.exe", "MuteScrollDesktop_1.2.3_x64-setup.exe.sig", "latest.json"]);
  const latest = JSON.parse(readFileSync(path.join(dir, "out2", "latest.json"), "utf8"));
  assert.equal(latest.version, "1.2.3");
  assert.equal(latest.rollout_pct, 0);
  assert.equal(latest.platforms[UPDATER_TARGET].signature, "c2lnbmF0dXJl");
  assert.equal(latest.platforms[UPDATER_TARGET].url, releaseAssetUrl("desktop-v1.2.3", "MuteScrollDesktop_1.2.3_x64-setup.exe"));
  const sums2 = readFileSync(path.join(dir, "out2", "SHA256SUMS"), "utf8").trim().split("\n");
  assert.equal(sums2.length, 3, "installer, signature and latest.json are summed");

  await assert.rejects(collectAssets({ bundleDir: bundle, out: path.join(dir, "out3"), version: "9.9.9", tag: "desktop-v9.9.9", extra: [] }), /no \*_9\.9\.9_/);
  rmSync(dir, { recursive: true, force: true });
});

test("app version comes from the workspace", () => {
  assert.match(appVersion(), /^\d+\.\d+\.\d+/);
});

test("release workflow runs only on manual dispatch, in the desktop-release environment", () => {
  const file = path.join(DESKTOP_DIR, "..", "..", ".github", "workflows", "desktop-release.yml");
  const wf = readFileSync(file, "utf8");
  const on = wf.slice(wf.indexOf("\non:"), wf.indexOf("\npermissions:"));
  assert.match(on, /workflow_dispatch:/);
  const triggers = [...on.matchAll(/^ {2}(\w+):/gm)].map((m) => m[1]);
  assert.deepEqual(triggers, ["workflow_dispatch"], "manual dispatch is the only trigger");
  assert.match(wf, /environment:\s*desktop-release/);
  // signing runs only when the operator has entered the secrets
  const signSteps = wf.split(/\n\s*- name: /).filter((s) => /sign/i.test(s.split("\n")[0]));
  assert.ok(signSteps.length >= 1);
  for (const s of signSteps) assert.match(s, /if: .*(has_esigner|has_updater_key)/, `guarded: ${s.split("\n")[0]}`);
  assert.ok(!/TAURI_SIGNING_PRIVATE_KEY:\s*\$\{\{\s*secrets/.test(wf.slice(0, wf.indexOf("jobs:"))), "no secrets at workflow level");
  assert.match(wf, /--latest=false/);
  // .cargo/config.toml builds into C:\msd-target on the dev PC: CI must build where its later
  // steps look (target\release\...), and a tag off main must not fail the tag check.
  assert.match(wf, /CARGO_TARGET_DIR: \$\{\{ github\.workspace \}\}\\apps\\desktop\\target/);
  assert.match(wf, /"--target-dir", "target"/);
  assert.match(wf, /\$global:LASTEXITCODE = 0/);
  assert.match(wf, /scripts\/release\/find-vc-redist\.ps1/, "the newest VC++ redist folder, never vswhere's first match");
  const ci = readFileSync(path.join(DESKTOP_DIR, "..", "..", ".github", "workflows", "desktop-ci.yml"), "utf8");
  assert.match(ci, /CARGO_TARGET_DIR: \$\{\{ github\.workspace \}\}\\apps\\desktop\\target/);
  assert.match(ci, /workspaces: apps\/desktop -> target/);
  assert.match(wf, /sha256/i);
  // assets come from release-assets.mjs (renamed installer, latest.json with rollout 0, sums)
  assert.match(wf, /node scripts\/release\/release-assets\.mjs/);
  assert.match(wf, /releases\/latest" --jq \.tag_name/, "the latest guard reads what the fallback resolves to");
  // drafts only: nothing in the workflow publishes a release
  assert.ok(!/gh release (edit|upload)[^\n]*--draft=false/.test(wf));
  assert.match(wf, /gh release create \$env:RELEASE_TAG @flags/);
  assert.match(wf, /"--draft"/);
});

test("test scripts run the uninstaller only with a fake profile (no real assistant config)", () => {
  // the bridge's --unregister-assistants resolves configs from USERPROFILE, APPDATA, LOCALAPPDATA
  const smoke = read("scripts", "release", "smoke-install.ps1");
  const runs = [...smoke.matchAll(/Start-Process -FilePath "\$InstallDir\\uninstall\.exe"/g)].length;
  const wrapped = [...smoke.matchAll(/Invoke-WithFakeProfile \{ Start-Process -FilePath "\$InstallDir\\uninstall\.exe"/g)].length;
  assert.ok(runs >= 1);
  assert.equal(wrapped, runs, "every uninstaller run in smoke-install.ps1 is wrapped");
  for (const k of ["USERPROFILE", "APPDATA", "LOCALAPPDATA"]) assert.match(smoke, new RegExp(`\\b${k} = `));
  assert.match(smoke, /CODEX_HOME = /);
  assert.match(smoke, /CLAUDE_CONFIG_DIR = /);
  const shots = read("scripts", "release", "screenshot-pages.ps1");
  const fn = shots.slice(shots.indexOf("function Start-Uninstaller"), shots.indexOf("\n}", shots.indexOf("function Start-Uninstaller")));
  assert.match(fn, /SetEnvironmentVariable\(\$k, \$fakeEnv\[\$k\]\)/);
  const outside = shots.replace(fn, "");
  assert.ok(!/uninstall\.exe"[^\n]*-ArgumentList|FilePath "\$InstallDir\\uninstall\.exe"/.test(outside), "screenshot-pages.ps1 starts the uninstaller only through Start-Uninstaller");
  // the screenshot run keeps data: /DELETEAPPDATA would also remove the dev app's folders
  assert.ok(!/DELETEAPPDATA"\)/.test(shots));
});

test("every release script parses", () => {
  const dir = D("scripts", "release");
  for (const f of readdirSync(dir).filter((n) => n.endsWith(".mjs"))) {
    execFileSync(process.execPath, ["--check", path.join(dir, f)], { stdio: "pipe" });
  }
});

test("no installer file runs PowerShell", () => {
  const dir = D("installer");
  const walk = (d) =>
    readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]));
  for (const f of walk(dir).filter((f) => /\.(nsh|nsi|txt)$/.test(f) && !f.includes("upstream"))) {
    assert.ok(!/(Exec\w*|nsExec::\w+|CreateShortcut|WriteRegStr)[^\n]*(powershell|pwsh)/i.test(readFileSync(f, "utf8")), f);
  }
});
