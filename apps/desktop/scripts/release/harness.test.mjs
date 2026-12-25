// node --test scripts/release/harness.test.mjs
// Static rules for the test harnesses and the desktop workflows (R3-M7, R3-M8): they parse, they
// never run an uninstaller or the app with the real profile, they carry no absolute paths, and
// every desktop workflow keeps the Desktop path filter.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const DESKTOP = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const REPO = path.resolve(DESKTOP, "../..");
const walk = (dir, filter) =>
  readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) return name === "node_modules" || name === "out" || name === "target" ? [] : walk(full, filter);
    return filter(full) ? [full] : [];
  });

test("every harness script parses", () => {
  const files = [...walk(path.join(DESKTOP, "tests"), (f) => f.endsWith(".mjs")), ...walk(path.join(DESKTOP, "fuzz"), (f) => f.endsWith(".mjs")), path.join(DESKTOP, "scripts", "check-bindings.mjs")];
  assert.ok(files.length >= 25, `${files.length} scripts`);
  for (const f of files) execFileSync(process.execPath, ["--check", f], { stdio: "pipe" });
});

test("harness scripts carry no absolute paths", () => {
  const files = walk(path.join(DESKTOP, "tests"), (f) => f.endsWith(".mjs"));
  for (const f of files) {
    const code = readFileSync(f, "utf8").replace(/^\s*\/\/.*$/gm, "");
    assert.ok(!/["'`][A-Za-z]:[\\/]/.test(code), `${path.relative(DESKTOP, f)} has a drive path in code`);
  }
});

test("installer tests run the uninstaller and the app only with the fake profile", () => {
  const dir = path.join(DESKTOP, "tests", "installer");
  const common = readFileSync(path.join(dir, "common.ps1"), "utf8");
  for (const k of ["USERPROFILE", "APPDATA", "LOCALAPPDATA"]) assert.match(common, new RegExp(`\\b${k} = `));
  for (const k of ["MSD_DATA_ROOT", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "HOME"]) assert.match(common, new RegExp(`\\b${k} = `));
  // Every Start-Process of uninstall.exe, an installer or the app sits inside an
  // `Invoke-WithFakeProfile $ctx { ... }` block (the block may span lines).
  const insideFakeProfile = (text, at) => {
    const start = text.lastIndexOf("Invoke-WithFakeProfile", at);
    if (start < 0) return false;
    const open = text.indexOf("{", start);
    if (open < 0 || open > at) return false;
    let depth = 0;
    for (let i = open; i < at; i += 1) {
      if (text[i] === "{") depth += 1;
      if (text[i] === "}") depth -= 1;
    }
    return depth > 0;
  };
  let wrapped = 0;
  for (const f of readdirSync(dir).filter((n) => n.endsWith(".ps1") && !["elevated.ps1", "second-user.ps1", "build-versions.ps1"].includes(n))) {
    const text = readFileSync(path.join(dir, f), "utf8").replace(/^\s*#.*$/gm, "");
    for (const m of text.matchAll(/Start-Process -FilePath [^\n]*?(uninstall\.exe|\$Installer|\$Newer|\$Older|MuteScrollDesktop\.exe|\$exe\b|\$run\.app)/g)) {
      assert.ok(insideFakeProfile(text, m.index), `${f}: ${m[0]}`);
      wrapped += 1;
    }
  }
  assert.ok(wrapped >= 4, `${wrapped} wrapped starts found`);
  assert.match(common, /Assert-CleanMachine/);
  assert.match(common, /refuse|exists \(\$where\)/i);
  // The VM-only scripts refuse to run without -OnTestVm.
  for (const f of ["elevated.ps1", "second-user.ps1"]) {
    const text = readFileSync(path.join(dir, f), "utf8");
    assert.match(text, /if \(-not \$OnTestVm\) \{[\s\S]*?exit 2/, f);
  }
});

test("the e2e harness and the soak start the app only with the fake profile", () => {
  const profile = readFileSync(path.join(DESKTOP, "tests", "e2e-native", "profile.mjs"), "utf8");
  for (const k of ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "MSD_DATA_ROOT", "WEBVIEW2_USER_DATA_FOLDER"]) assert.match(profile, new RegExp(`${k}:`));
  for (const f of ["run.mjs", "start-app.mjs"]) {
    const text = readFileSync(path.join(DESKTOP, "tests", "e2e-native", f), "utf8");
    assert.match(text, /makeProfile\(work/, f);
    assert.match(text, /startApp\(\{ exe: app, env,/, `${f} starts the copied app with the profile env`);
  }
});

test("the fake runtime launcher needs no C runtime", () => {
  const c = readFileSync(path.join(DESKTOP, "tests", "e2e-native", "fake-runtime", "launcher.c"), "utf8");
  assert.deepEqual([...c.matchAll(/#include\s+<([^>]+)>/g)].map((m) => m[1]), ["windows.h"]);
  assert.match(c, /JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE/);
  assert.match(c, /msd-fake-llama-server\.exe/);
});

test("every desktop workflow keeps the Desktop path filter", () => {
  const dir = path.join(REPO, ".github", "workflows");
  const files = readdirSync(dir).filter((f) => /^desktop-.*\.yml$/.test(f));
  for (const name of ["desktop-ci.yml", "desktop-release.yml", "desktop-linux.yml", "desktop-runtime.yml", "desktop-mcp.yml", "desktop-e2e.yml", "desktop-installer.yml"]) assert.ok(files.includes(name), name);
  for (const f of files) {
    const wf = readFileSync(path.join(dir, f), "utf8");
    assert.match(wf, /permissions:\s*\n\s*contents: read/, `${f}: read-only token`);
    if (f === "desktop-release.yml") continue; // manual dispatch only (release.test.mjs)
    if (f === "desktop-runtime.yml") {
      // Runtime gates run on runtime inputs only (plan 9.1 "on runtime bumps", R3-M7), with
      // .gitattributes and its own file in both lists.
      for (const trigger of ["push", "pull_request"]) {
        const block = wf.match(new RegExp(`\\n  ${trigger}:\\n(?:    .*\\n|      - .*\\n)+`))?.[0] ?? "";
        for (const input of ["apps/desktop/resources/components.toml", "apps/desktop/crates/msd-runtime/**", "apps/desktop/scripts/release/runtime-gate.mjs", ".github/workflows/desktop-runtime.yml", ".gitattributes"]) {
          assert.ok(block.includes(`- "${input}"`), `${f}: ${trigger} runs on ${input}`);
        }
        assert.ok(!block.includes('"apps/desktop/**"'), `${f}: ${trigger} is not on every desktop push`);
      }
      assert.match(wf, /branches: \["desktop\/\*\*"\]/, `${f}: pushes to desktop/** only`);
      assert.match(wf, /--sde-cpu nhm/, `${f}: the Nehalem smoke`);
      continue;
    }
    for (const trigger of ["push", "pull_request"]) {
      const block = new RegExp(`\\n  ${trigger}:[\\s\\S]*?paths: \\["apps/desktop/\\*\\*", "\\.github/workflows/desktop-\\*\\.yml", "\\.gitattributes"\\]`);
      assert.match(wf, block, `${f}: ${trigger} keeps the Desktop path filter`);
    }
    assert.match(wf, /branches: \["desktop\/\*\*"\]/, `${f}: pushes to desktop/** only`);
    assert.ok(!/apps\/api-mcp|apps\/web/.test(wf.replace(/^\s*#.*$/gm, "")), `${f} never builds web or API`);
  }
  const ci = readFileSync(path.join(dir, "desktop-ci.yml"), "utf8");
  assert.match(ci, /check-bindings\.mjs/);
  assert.match(ci, /npm audit --omit=dev --audit-level=high/);
  assert.match(ci, /cargo deny --locked check/);
  const mcp = readFileSync(path.join(dir, "desktop-mcp.yml"), "utf8");
  assert.match(mcp, /@modelcontextprotocol\/inspector@2\.20\.0/);
  assert.match(mcp, /--engine-strict/);
  const runtime = readFileSync(path.join(dir, "desktop-runtime.yml"), "utf8");
  for (const step of ["fetch-runtime.mjs", "runtime-gate.mjs deps", "runtime-gate.mjs flags", "tiny-gguf.mjs", "--copy-to", "--sde-cpu snb"]) assert.ok(runtime.includes(step), step);
  const release = readFileSync(path.join(dir, "desktop-release.yml"), "utf8");
  assert.match(release, /runtime-gate\.mjs deps --dir \$env:MSD_RUNTIME_STAGE --vcredist require/);
  // R3-N5: the installer suite runs on a throw-away runner (it writes the per-user HKCU keys).
  const suite = readFileSync(path.join(dir, "desktop-installer.yml"), "utf8");
  for (const step of [
    "build-installer.ps1 -UseMsvc",
    "-VcRedistDir $env:MSD_VC_REDIST",
    "runtime-gate.mjs deps --dir $env:MSD_RUNTIME_STAGE --vcredist require",
    "smoke-install.ps1",
    "build-versions.ps1 -UseMsvc",
    "silent.ps1",
    "uninstall-keep-data.ps1",
    "downgrade.ps1",
    "upgrade-locked.ps1",
    "foreach ($run in 1..4)",
  ]) assert.ok(suite.includes(step), `desktop-installer.yml: ${step}`);
  assert.ok(!/secrets\./.test(suite), "desktop-installer.yml reads no secret");
  // vswhere lists the VC++ redist folders oldest first (14.29 on a VS 2026 image), and that copy
  // next to llama-server.exe crashes it at start: every workflow takes find-vc-redist.ps1's newest.
  for (const f of readdirSync(dir).filter((n) => /^desktop-.*\.yml$/.test(n))) {
    const wf = readFileSync(path.join(dir, f), "utf8");
    assert.ok(!/VC\\Redist\\MSVC/.test(wf), `${f}: finds the VC++ redist with find-vc-redist.ps1, not its own vswhere -find`);
  }
  for (const wf of [runtime, release, suite]) assert.match(wf, /scripts\/release\/find-vc-redist\.ps1/);
  // Elevated runners: WebView2 takes its debugging port from the machine policy, which holds
  // one port, so every harness run in a workflow that sets it uses that same port.
  const e2e = readFileSync(path.join(dir, "desktop-e2e.yml"), "utf8");
  for (const [name, wf, portFlag] of [["desktop-e2e.yml", e2e, /--cdp-port (\d+)/g], ["desktop-installer.yml", suite, /-DebugPort (\d+)/g]]) {
    const policy = /ci-webview2-port\.ps1 -Port (\d+)/.exec(wf)?.[1];
    assert.ok(policy, `${name} sets the WebView2 debugging port policy`);
    for (const m of wf.matchAll(portFlag)) assert.equal(m[1], policy, `${name}: ${m[0]} matches the policy port ${policy}`);
  }
  const finder = readFileSync(path.join(DESKTOP, "scripts", "release", "find-vc-redist.ps1"), "utf8");
  assert.match(finder, /Sort-Object Version -Descending/, "the newest folder by file version");
  assert.match(finder, /param\(\[string\]\$MinVersion = "14\.40"\)/);
  assert.ok(!/elevated\.ps1|second-user\.ps1/.test(suite), "the VM-only scripts stay off the runner");
});

// GitHub refuses the whole file when workflow-level or job-level env uses a context it does not
// offer there (runner, env, steps, job ...): run 51495613404 failed that way (R3-N1).
export function envContextProblems(wf) {
  const allowed = new Set(["github", "needs", "strategy", "matrix", "vars", "secrets", "inputs"]);
  const lines = wf.split(/\r?\n/);
  const problems = [];
  let inJobs = false;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^jobs:\s*$/.test(line)) inJobs = true;
    else if (/^\S/.test(line)) inJobs = false;
    // `env:` at the top level, or right under a job id (4 spaces inside `jobs:`).
    const envIndent = /^env:\s*$/.test(line) ? 0 : inJobs && /^ {4}env:\s*$/.test(line) ? 4 : -1;
    if (envIndent < 0) continue;
    for (let j = i + 1; j < lines.length; j++) {
      const inner = lines[j];
      if (inner.trim() === "" || /^\s*#/.test(inner)) continue;
      if (inner.length - inner.trimStart().length <= envIndent) break;
      for (const m of inner.matchAll(/\$\{\{\s*([^}]*)\}\}/g)) {
        for (const ref of m[1].matchAll(/(?<![\w.'"-])([a-z_]+)\s*(?:\.|\[)/gi)) {
          if (!allowed.has(ref[1]) && !/^(format|contains|startsWith|endsWith|join|toJSON|fromJSON|hashFiles)$/.test(ref[1])) {
            problems.push(`line ${j + 1}: '${ref[1]}' is not available in ${envIndent ? "jobs.<id>.env" : "env"}`);
          }
        }
      }
    }
  }
  return problems;
}

test("workflow and job env use only the contexts GitHub offers there", () => {
  assert.deepEqual(envContextProblems("jobs:\n  a:\n    env:\n      X: ${{ runner.temp }}\\x\n    steps: []\n"), ["line 4: 'runner' is not available in jobs.<id>.env"]);
  assert.deepEqual(envContextProblems("env:\n  X: ${{ github.workspace }}\njobs:\n  a:\n    env:\n      Y: ${{ inputs.tag }}\n    steps:\n      - env:\n          Z: ${{ runner.temp }}\n"), []);
  const dir = path.join(REPO, ".github", "workflows");
  for (const f of readdirSync(dir).filter((name) => /^desktop-.*\.yml$/.test(name))) {
    assert.deepEqual(envContextProblems(readFileSync(path.join(dir, f), "utf8")), [], f);
  }
});
