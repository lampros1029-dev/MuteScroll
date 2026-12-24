#!/usr/bin/env node
// Runtime gates for the pinned llama.cpp build (ULTRAPLAN 4.1, R3-M7). Used by
// .github/workflows/desktop-runtime.yml and runnable on a dev PC against D:\msd-dev-data\components.
//
//   node scripts/release/runtime-gate.mjs deps  --dir <runtime dir> [--vcredist bundled|require]
//       Every DLL that the shipped server files (crates/msd-components/src/server_files.rs) import
//       is a Windows system DLL, another shipped server file, the Visual C++ runtime (bundled:
//       prepare-bundle copies it next to the runtime; require: it must already be in <dir>), or
//       vulkan-1.dll for ggml-vulkan.dll only (the GPU driver installs it; ggml skips the Vulkan
//       backend when it is missing).
//   node scripts/release/runtime-gate.mjs flags --exe <llama-server.exe>
//       `llama-server --help` lists every flag msd-runtime passes (read from launch.rs and models.rs).
//   node scripts/release/runtime-gate.mjs smoke --exe <llama-server.exe> --model <file.gguf>
//         [--roles chat,embed] [--copy-to <dir>] [--sde <sde.exe> --sde-cpu snb] [--expect-cpu <name>]
//       Starts llama-server on the CPU with the flags msd-runtime uses for each role, waits for
//       /health, then asks /completion (chat) or /v1/embeddings (embed). --copy-to first copies the
//       runtime folder and the model there (use a Greek path with a space); --sde runs the server
//       under Intel SDE with that CPU (for example snb: AVX without AVX2).
// Exit code 1 when a gate fails.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync } from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { compareVersions, peFileVersion, peImportsOfFile, peLinkerVersion, vcRuntimeFloor } from "./peimports.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
export const DESKTOP = path.resolve(here, "../..");

// ---------------------------------------------------------------------------
// Sources of truth in the Rust tree
// ---------------------------------------------------------------------------

/** The pinned server files: `file("name", size, "sha256")` in server_files.rs. */
export function serverFilesFromRust(source) {
  return [...source.matchAll(/file\(\s*"([^"]+)"\s*,\s*(\d+)\s*,\s*"([0-9a-f]{64})"\s*\)/g)].map((m) => ({
    name: m[1],
    size: Number(m[2]),
    sha256: m[3],
  }));
}

/** Drops `#[cfg(test)] mod tests { … }` and everything after it (the tests' own literals). */
function withoutTests(source) {
  const at = source.search(/#\[cfg\(test\)\]\s*mod\s+tests/);
  return at < 0 ? source : source.slice(0, at);
}

/**
 * Flags `LaunchPlan::args` passes (launch.rs) plus the probes other files run with `.arg("--x")`
 * (models.rs `--list-devices`, startcheck.rs and repair.rs `--version`). `others` is one source
 * or a list of them.
 */
export function flagsFromRust(launchSource, others = "") {
  const modelsSource = (Array.isArray(others) ? others : [others]).map(withoutTests).join("\n");
  const flags = new Set();
  const body = withoutTests(launchSource);
  const fnAt = body.search(/pub fn args\s*\(/);
  if (fnAt < 0) throw new Error("launch.rs: pub fn args not found");
  // The function body: from its first `{` to the matching `}`.
  let depth = 0;
  let start = body.indexOf("{", fnAt);
  let end = start;
  for (let i = start; i < body.length; i += 1) {
    if (body[i] === "{") depth += 1;
    if (body[i] === "}") {
      depth -= 1;
      if (depth === 0) {
        end = i;
        break;
      }
    }
  }
  for (const m of body.slice(start, end).matchAll(/"(--?[a-z][a-z0-9-]*)"/g)) flags.add(m[1]);
  for (const m of modelsSource.matchAll(/\.arg\(\s*"(--?[a-z][a-z0-9-]*)"\s*\)/g)) flags.add(m[1]);
  return [...flags];
}

/** The option names `llama-server --help` documents ("-t,    --threads N  text" → -t, --threads). */
export function helpFlags(helpText) {
  const flags = new Set();
  for (const line of helpText.split(/\r?\n/)) {
    // "-fit,  --fit [on|off]   text", "--ui,  --webui, --no-ui, --no-webui   text": a flag, an
    // optional value without spaces, then ", " (any spaces) before the next flag.
    let rest = line;
    for (;;) {
      const flag = /^(--?[A-Za-z0-9][\w-]*)/.exec(rest);
      if (!flag) break;
      flags.add(flag[1]);
      rest = rest.slice(flag[1].length);
      rest = rest.slice(/^(?:[ =](?!-)\S+)?/.exec(rest)[0].length);
      const sep = /^,\s*(?=-)/.exec(rest);
      if (!sep) break;
      rest = rest.slice(sep[0].length);
    }
  }
  return flags;
}

// ---------------------------------------------------------------------------
// Dependency gate
// ---------------------------------------------------------------------------

/** DLLs every supported Windows (10 1809+, 11) ships in System32. Lower case. */
export const SYSTEM_DLLS = new Set([
  "kernel32.dll", "kernelbase.dll", "ntdll.dll", "advapi32.dll", "user32.dll", "gdi32.dll", "shell32.dll",
  "shlwapi.dll", "ole32.dll", "oleaut32.dll", "combase.dll", "ws2_32.dll", "crypt32.dll", "bcrypt.dll",
  "ncrypt.dll", "secur32.dll", "psapi.dll", "version.dll", "winmm.dll", "dbghelp.dll", "setupapi.dll",
  "cfgmgr32.dll", "dxgi.dll", "d3d12.dll", "d3d11.dll", "dxcore.dll", "powrprof.dll", "iphlpapi.dll",
  "userenv.dll", "rpcrt4.dll", "comctl32.dll", "comdlg32.dll", "imm32.dll", "msvcrt.dll", "ucrtbase.dll",
  "wintrust.dll", "normaliz.dll", "dwmapi.dll", "uxtheme.dll", "winhttp.dll", "wininet.dll", "mswsock.dll",
]);
/** The Visual C++ runtime the official llama.cpp zip needs but does not carry. */
export const VC_RUNTIME = new Set(["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140_1.dll", "msvcp140_2.dll", "concrt140.dll", "vcomp140.dll"]);
/** Installed by GPU drivers, never by Windows or by us: allowed only for these importers. */
export const DRIVER_DLLS = new Map([["vulkan-1.dll", new Set(["ggml-vulkan.dll"])]]);

export function isSystemDll(name) {
  const n = name.toLowerCase();
  return n.startsWith("api-ms-win-") || n.startsWith("ext-ms-win-") || SYSTEM_DLLS.has(n);
}

const readPe = (f, read) => {
  try {
    return read(readFileSync(f));
  } catch {
    return null;
  }
};

/**
 * Classifies every import of every shipped file. `importsOf(file)` returns the DLL names a file
 * imports (tests pass a fake). VC++ DLLs next to the runtime must be at least `vcFloor` (from the
 * shipped files' linker versions, never below 14.40): an older msvcp140.dll there wins over the
 * PC's own copy and crashes llama-server at start. `versionOf` and `linkerOf` read the files
 * (tests pass fakes). Returns { ok, rows: [{ file, dll, kind }], problems: [string], vcFloor }.
 */
export function dependencyGate({
  dir,
  shipped,
  vcredist = "bundled",
  importsOf = (f) => {
    const { imports, delayImports } = peImportsOfFile(f);
    return [...imports, ...delayImports];
  },
  listDir = readdirSync,
  versionOf = (f) => readPe(f, peFileVersion),
  linkerOf = (f) => readPe(f, peLinkerVersion),
}) {
  const present = new Set(listDir(dir).map((f) => f.toLowerCase()));
  const shippedLower = new Set(shipped.map((f) => f.toLowerCase()));
  const rows = [];
  const problems = [];
  const vcFloor = vcRuntimeFloor(shipped.filter((f) => present.has(f.toLowerCase())).map((f) => linkerOf(path.join(dir, f))));
  for (const name of listDir(dir)) {
    if (!VC_RUNTIME.has(name.toLowerCase())) continue;
    const version = versionOf(path.join(dir, name));
    if (!version) problems.push(`${name} next to the runtime has no file version, so it cannot be checked against ${vcFloor}`);
    else if (compareVersions(version, vcFloor) < 0) {
      problems.push(`${name} next to the runtime is ${version}, older than ${vcFloor}: llama-server would crash at start (0xC0000005). Take the newest VC++ redist folder (scripts/release/find-vc-redist.ps1).`);
    }
  }
  for (const file of shipped) {
    if (!present.has(file.toLowerCase())) {
      problems.push(`${file}: missing from ${dir}`);
      continue;
    }
    for (const dll of importsOf(path.join(dir, file))) {
      const n = dll.toLowerCase();
      let kind;
      if (shippedLower.has(n)) kind = "shipped";
      else if (isSystemDll(n)) kind = "system";
      else if (VC_RUNTIME.has(n)) {
        if (present.has(n)) kind = "vc-runtime (next to it)";
        else if (vcredist === "bundled") kind = "vc-runtime (prepare-bundle copies it)";
        else kind = null;
      } else if (DRIVER_DLLS.has(n) && DRIVER_DLLS.get(n).has(file.toLowerCase())) kind = "gpu driver (optional backend)";
      else if (present.has(n)) kind = null; // next to it but not a pinned server file: would not ship
      else kind = null;
      rows.push({ file, dll, kind: kind ?? "UNRESOLVED" });
      if (!kind) {
        problems.push(present.has(n)
          ? `${file} imports ${dll}, which is in the folder but not a pinned server file (server_files.rs), so the app would not ship it`
          : `${file} imports ${dll}, which is neither a Windows system DLL nor shipped next to it`);
      }
    }
  }
  return { ok: problems.length === 0, rows, problems, vcFloor };
}

// ---------------------------------------------------------------------------
// Smoke
// ---------------------------------------------------------------------------

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

/** The arguments msd-runtime's LaunchPlan builds for a role (mirrors launch.rs on the CPU). */
export function roleArgs(role, { model, port, key, ctx = 256, threads = 2 }) {
  const a = ["-m", model];
  if (role === "chat") a.push("-c", String(ctx), "--fit", "on", "--fit-target", "1024", "-np", "1", "--jinja", "--reasoning-budget", "0", "--no-mmproj", "--cache-prompt");
  else if (role === "embed") a.push("--embeddings", "--pooling", "mean", "-c", String(ctx), "-b", String(ctx), "-ub", String(ctx), "-np", "1", "--no-mmproj");
  else throw new Error(`role ${role}`);
  a.push("-t", String(threads), "-dev", "none", "--host", "127.0.0.1", "--port", String(port), "--api-key", key, "--no-webui");
  return a;
}

async function waitHealthy(port, child, ms) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (child.exitCode !== null) throw new Error(`llama-server exited with ${child.exitCode} before it was healthy`);
    try {
      const res = await fetch(`http://127.0.0.1:${port}/health`);
      if (res.ok) return;
    } catch {
      // not listening yet
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`llama-server was not healthy within ${ms / 1000} s`);
}

function copyDir(from, to) {
  mkdirSync(to, { recursive: true });
  for (const entry of readdirSync(from)) {
    const src = path.join(from, entry);
    if (statSync(src).isDirectory()) copyDir(src, path.join(to, entry));
    else copyFileSync(src, path.join(to, entry));
  }
}

/** Parses `tasklist /fo csv /nh` rows ("image","pid",…) into { image, pid, rest: [cells] }. */
export function parseTasklist(text) {
  const rows = [];
  for (const line of String(text).split(/\r?\n/)) {
    const cells = [...line.matchAll(/"([^"]*)"/g)].map((m) => m[1]);
    if (cells.length >= 2 && /^\d+$/.test(cells[1])) rows.push({ image: cells[0], pid: Number(cells[1]), rest: cells.slice(2) });
  }
  return rows;
}

/** PIDs of the llama-server.exe processes running now (tasklist, read only). */
export function llamaServerPids() {
  const res = spawnSync("tasklist", ["/fi", "imagename eq llama-server.exe", "/fo", "csv", "/nh"], { encoding: "utf8", windowsHide: true });
  return new Set(parseTasklist(res.stdout || "").map((r) => r.pid));
}

/**
 * The ggml-cpu-*.dll that llama-server processes started after `before` have loaded, from
 * `tasklist /m` (read only). It needs no extra logging: verbose logging under Intel SDE reaches
 * a vcruntime140 AVX-512 path the host CPU reports, which SDE then flags for the emulated chip.
 */
export function cpuBackendModules(before) {
  const res = spawnSync("tasklist", ["/m", "ggml-cpu*", "/fo", "csv", "/nh"], { encoding: "utf8", windowsHide: true });
  return parseTasklist(res.stdout || "")
    .filter((r) => r.image.toLowerCase() === "llama-server.exe" && !before.has(r.pid))
    .flatMap((r) => r.rest.join(",").split(",").map((m) => m.trim()).filter(Boolean));
}

/**
 * Windows and compiler runtime DLLs whose own CPU dispatch reads the features Windows reports
 * (IsProcessorFeaturePresent, shared memory), which Intel SDE cannot emulate: on the runner's
 * AVX-512 Xeon, vcruntime140's memcpy takes its AVX path even under `-nhm`. On a real old CPU,
 * Windows reports the real features. An illegal instruction there is SDE's view, not ours.
 */
export const SDE_HOST_DISPATCH_DLLS = new Set(["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "ucrtbase.dll", "ntdll.dll", "kernelbase.dll", "kernel32.dll"]);

/**
 * The chip-check errors in SDE's output (`-chip_check_die 0`: warn and continue):
 * [{ chip, instruction, image }], image the DLL or exe base name ("(unknown)" without one).
 */
export function sdeChipErrors(log) {
  const errors = [];
  const re = /SDE-ERROR: Executed instruction not valid for specified chip \(([^)]+)\): \S+: ([^\r\n]+)(?:\r?\n\s*Image: ([^\r\n]+))?/g;
  for (const m of String(log).matchAll(re)) {
    const image = m[3] ? path.win32.basename(m[3].replace(/\+0x[0-9a-f]+\s*$/i, "").trim()) : "(unknown)";
    errors.push({ chip: m[1], instruction: m[2].trim(), image });
  }
  return errors;
}

/** Runs one role. Returns { role, ok, detail, stderrTail, ms, cpuModules }. */
export async function smokeRole(role, { exe, model, sde, sdeCpu, timeoutMs = 120000, env = {}, probeCpu = false }) {
  const before = probeCpu ? llamaServerPids() : new Set();
  const port = await freePort();
  const key = `smoke-${Math.random().toString(36).slice(2)}`;
  const args = roleArgs(role, { model, port, key });
  const command = sde ? sde : exe;
  // `-chip_check_die 0`: SDE reports an instruction the emulated chip lacks and goes on, so the
  // gate can tell the runtime's own code from host-dispatched Windows code (SDE_HOST_DISPATCH_DLLS).
  const commandArgs = sde ? [`-${sdeCpu}`, "-chip_check_die", "0", "--", exe, ...args] : args;
  const started = Date.now();
  // Like msd-runtime: the runtime's own folder is the working directory, the model an absolute path.
  const child = spawn(command, commandArgs, { cwd: path.dirname(exe), env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  let stderr = "";
  child.stdout.on("data", (d) => (stderr += d.toString()));
  child.stderr.on("data", (d) => (stderr += d.toString()));
  try {
    await waitHealthy(port, child, timeoutMs);
    const headers = { "Content-Type": "application/json", Authorization: `Bearer ${key}` };
    let detail;
    if (role === "chat") {
      const res = await fetch(`http://127.0.0.1:${port}/completion`, { method: "POST", headers, body: JSON.stringify({ prompt: "hello world", n_predict: 8, temperature: 0 }) });
      const body = await res.json();
      if (!res.ok || typeof body.content !== "string") throw new Error(`/completion: HTTP ${res.status} ${JSON.stringify(body).slice(0, 300)}`);
      detail = `completion: ${body.tokens_predicted ?? "?"} tokens`;
    } else {
      const res = await fetch(`http://127.0.0.1:${port}/v1/embeddings`, { method: "POST", headers, body: JSON.stringify({ input: ["hello world", "γεια σου κόσμε"] }) });
      const body = await res.json();
      const dims = (body.data ?? []).map((d) => d.embedding?.length ?? 0);
      if (!res.ok || dims.length !== 2 || dims.some((n) => n < 1)) throw new Error(`/v1/embeddings: HTTP ${res.status} ${JSON.stringify(body).slice(0, 300)}`);
      detail = `embeddings: ${dims.join(", ")} values`;
    }
    const unauthorized = await fetch(`http://127.0.0.1:${port}/v1/models`);
    if (unauthorized.status !== 401) throw new Error(`a request without the API key got HTTP ${unauthorized.status}, not 401`);
    // While it still runs: which CPU backend variant it loaded.
    const cpuModules = probeCpu ? cpuBackendModules(before) : [];
    return { role, ok: true, detail, ms: Date.now() - started, log: stderr, cpuModules, stderrTail: stderr.split(/\r?\n/).filter(Boolean).slice(-6) };
  } catch (err) {
    return { role, ok: false, detail: err.message, ms: Date.now() - started, log: stderr, stderrTail: stderr.split(/\r?\n/).filter(Boolean).slice(-15) };
  } finally {
    child.kill();
    await new Promise((r) => (child.exitCode !== null ? r() : child.once("exit", r)));
  }
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function arg(name, fallback = undefined) {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
}

async function main() {
  const command = process.argv[2];
  if (command === "deps") {
    const dir = path.resolve(arg("dir") ?? "");
    const shipped = serverFilesFromRust(readFileSync(path.join(DESKTOP, "crates/msd-components/src/server_files.rs"), "utf8")).map((f) => f.name);
    if (!shipped.length) throw new Error("server_files.rs: no pinned server files found");
    const result = dependencyGate({ dir, shipped, vcredist: arg("vcredist", "bundled") });
    const byKind = {};
    for (const r of result.rows) byKind[r.kind] = (byKind[r.kind] ?? new Set()).add(r.dll.toLowerCase());
    for (const [kind, dlls] of Object.entries(byKind)) console.log(`${kind}: ${[...dlls].sort().join(", ")}`);
    console.log(`vc-runtime floor for DLLs next to it: ${result.vcFloor}`);
    for (const p of result.problems) console.error(`FAIL ${p}`);
    console.log(result.ok ? `deps: ok (${shipped.length} server files, ${result.rows.length} imports)` : `deps: ${result.problems.length} problem(s)`);
    return result.ok;
  }
  if (command === "flags") {
    const exe = path.resolve(arg("exe") ?? "");
    const runtimeSrc = path.join(DESKTOP, "crates/msd-runtime/src");
    const probes = [
      ...readdirSync(runtimeSrc).filter((f) => f.endsWith(".rs") && f !== "launch.rs").map((f) => path.join(runtimeSrc, f)),
      path.join(DESKTOP, "src-tauri/src/commands/repair.rs"),
    ].filter((f) => existsSync(f));
    const wanted = flagsFromRust(
      readFileSync(path.join(runtimeSrc, "launch.rs"), "utf8"),
      probes.map((f) => readFileSync(f, "utf8")),
    );
    const help = spawnSync(exe, ["--help"], { cwd: path.dirname(exe), encoding: "utf8", timeout: 120000, windowsHide: true });
    const text = `${help.stdout ?? ""}\n${help.stderr ?? ""}`;
    const documented = helpFlags(text);
    if (documented.size < 20) throw new Error(`llama-server --help listed only ${documented.size} flags (exit ${help.status}): ${text.slice(0, 400)}`);
    const missing = wanted.filter((f) => !documented.has(f));
    console.log(`flags msd-runtime passes: ${wanted.join(" ")}`);
    for (const f of missing) console.error(`FAIL llama-server --help does not list ${f}`);
    console.log(missing.length ? `flags: ${missing.length} missing` : `flags: ok (${wanted.length} flags, ${documented.size} documented)`);
    return missing.length === 0;
  }
  if (command === "smoke") {
    let exe = path.resolve(arg("exe") ?? "");
    let model = path.resolve(arg("model") ?? "");
    const copyTo = arg("copy-to");
    if (copyTo) {
      const runtimeCopy = path.join(path.resolve(copyTo), "χρόνος εκτέλεσης");
      copyDir(path.dirname(exe), runtimeCopy);
      exe = path.join(runtimeCopy, path.basename(exe));
      const modelCopy = path.join(path.resolve(copyTo), "μοντέλα δοκιμής", "μικρό μοντέλο.gguf");
      mkdirSync(path.dirname(modelCopy), { recursive: true });
      copyFileSync(model, modelCopy);
      model = modelCopy;
      console.log(`copied the runtime to ${runtimeCopy} and the model to ${modelCopy}`);
    }
    if (!existsSync(exe)) throw new Error(`${exe} not found`);
    if (!existsSync(model)) throw new Error(`${model} not found`);
    const sde = arg("sde");
    const sdeCpu = arg("sde-cpu", "snb");
    const expectCpu = arg("expect-cpu");
    let ok = true;
    for (const role of (arg("roles", "chat,embed")).split(",")) {
      const r = await smokeRole(role, { exe, model, sde, sdeCpu, probeCpu: Boolean(expectCpu), timeoutMs: Number(arg("timeout-s", sde ? 900 : 120)) * 1000 });
      console.log(`${r.ok ? "PASS" : "FAIL"} ${role}${sde ? ` under SDE -${sdeCpu}` : ""}: ${r.detail} (${(r.ms / 1000).toFixed(1)} s)`);
      for (const line of r.stderrTail) console.log(`    ${line}`);
      if (sde) {
        // Any instruction the emulated chip lacks in the runtime's own files fails the gate.
        const errors = sdeChipErrors(r.log);
        const ours = errors.filter((e) => !SDE_HOST_DISPATCH_DLLS.has(e.image.toLowerCase()));
        const host = errors.filter((e) => SDE_HOST_DISPATCH_DLLS.has(e.image.toLowerCase()));
        if (host.length) console.log(`    NOTE ${host.length} SDE chip warning(s) in Windows runtime DLLs (host-dispatched): ${[...new Set(host.map((e) => `${e.image}: ${e.instruction}`))].slice(0, 3).join("; ")}`);
        for (const e of ours.slice(0, 5)) console.log(`    SDE: ${e.image} executed ${e.instruction}, not valid on ${e.chip}`);
        if (ours.length) {
          console.log(`FAIL ${role}: ${ours.length} instruction(s) the ${sdeCpu} chip lacks in the runtime's own files`);
          r.ok = false;
        }
      }
      if (r.ok && expectCpu) {
        // The loaded ggml-cpu-<variant>.dll (tasklist /m), not a log line: b13465 logs the backend
        // only at verbosity 4, and verbose logging under SDE trips a host-only vcruntime path.
        console.log(`    cpu backend loaded: ${r.cpuModules.join(", ") || "(none found)"}`);
        const want = new RegExp(`^ggml-cpu-(${expectCpu})\\.dll$`, "i");
        if (!r.cpuModules.length || !r.cpuModules.every((m) => want.test(m))) {
          console.log(`FAIL ${role}: llama-server did not load the ${expectCpu} CPU backend`);
          r.ok = false;
        }
      }
      ok &&= r.ok;
    }
    return ok;
  }
  console.error("usage: runtime-gate.mjs deps|flags|smoke ... (see the header)");
  return false;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().then(
    (ok) => process.exit(ok ? 0 : 1),
    (err) => {
      console.error(`runtime-gate: ${err.message}`);
      process.exit(1);
    },
  );
}
