// node --test scripts/release/runtime-gate.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { peImports } from "./peimports.mjs";
import { dependencyGate, DESKTOP, flagsFromRust, helpFlags, isSystemDll, roleArgs, serverFilesFromRust } from "./runtime-gate.mjs";
import { tinyGguf, tinyVocab } from "./tiny-gguf.mjs";

/** A minimal PE32+ image: one section holding an import table and a delay-load table. */
function fakePe(imports, delayImports = []) {
  const fileAlign = 0x200;
  const sectionRva = 0x1000;
  const sectionRaw = 0x200;
  const body = Buffer.alloc(0x400);
  let cursor = 0;
  const names = [...imports, ...delayImports].map((n) => {
    const at = 0x200 + cursor;
    body.write(`${n}\0`, at, "latin1");
    cursor += n.length + 1;
    return sectionRva + at;
  });
  // Import descriptors at 0x000 (20 bytes each, Name RVA at +12), zero terminated.
  imports.forEach((_, i) => body.writeUInt32LE(names[i], i * 20 + 12));
  // Delay descriptors at 0x100 (32 bytes each, Attributes=1, DllNameRVA at +4), zero terminated.
  delayImports.forEach((_, i) => {
    body.writeUInt32LE(1, 0x100 + i * 32);
    body.writeUInt32LE(names[imports.length + i], 0x100 + i * 32 + 4);
  });
  const header = Buffer.alloc(sectionRaw);
  header.write("MZ", 0, "latin1");
  header.writeUInt32LE(0x40, 0x3c);
  header.write("PE\0\0", 0x40, "latin1");
  header.writeUInt16LE(0x8664, 0x44); // machine
  header.writeUInt16LE(1, 0x46); // sections
  const optionalSize = 112 + 16 * 8;
  header.writeUInt16LE(optionalSize, 0x40 + 20);
  const opt = 0x40 + 24;
  header.writeUInt16LE(0x20b, opt);
  header.writeBigUInt64LE(0x140000000n, opt + 24);
  header.writeUInt32LE(fileAlign, opt + 36);
  header.writeUInt32LE(16, opt + 108);
  header.writeUInt32LE(sectionRva, opt + 112 + 8); // import directory
  if (delayImports.length) header.writeUInt32LE(sectionRva + 0x100, opt + 112 + 13 * 8);
  const section = opt + optionalSize;
  header.write(".idata\0\0", section, "latin1");
  header.writeUInt32LE(body.length, section + 8);
  header.writeUInt32LE(sectionRva, section + 12);
  header.writeUInt32LE(body.length, section + 16);
  header.writeUInt32LE(sectionRaw, section + 20);
  return Buffer.concat([header, body]);
}

test("the PE reader lists imports and delay-load imports", () => {
  const pe = peImports(fakePe(["KERNEL32.dll", "llama.dll"], ["vulkan-1.dll"]));
  assert.equal(pe.pe32plus, true);
  assert.equal(pe.machine, 0x8664);
  assert.deepEqual(pe.imports, ["KERNEL32.dll", "llama.dll"]);
  assert.deepEqual(pe.delayImports, ["vulkan-1.dll"]);
  assert.throws(() => peImports(Buffer.from("not a PE file at all, just text".padEnd(128))), /not a PE/);
  assert.throws(() => peImports(Buffer.alloc(10)), /truncated/);
});

test("the PE reader reads this Node binary on Windows", { skip: process.platform !== "win32" }, () => {
  const { imports } = peImports(readFileSync(process.execPath));
  assert.ok(imports.some((n) => n.toLowerCase() === "kernel32.dll"), imports.join(", "));
});

test("help parsing finds flags in llama-server's two-column layout", () => {
  const help = [
    "-t,    --threads N                      number of CPU threads",
    "-fit,  --fit [on|off]                   whether to adjust unset arguments",
    "-fitt, --fit-target MiB0,MiB1,MiB2,...",
    "--ui,  --webui, --no-ui, --no-webui     whether to enable Llama Chat",
    "--mmproj-auto, --no-mmproj, --no-mmproj-auto",
    "-dev,  --device <dev1,dev2,..>          comma-separated list of devices",
    "                                        use --list-devices to see a list",
    "--pooling {none,mean,cls,last,rank}     pooling type",
  ].join("\n");
  const flags = helpFlags(help);
  for (const f of ["-t", "--threads", "-fit", "--fit", "-fitt", "--fit-target", "--no-webui", "--webui", "--no-mmproj", "-dev", "--device", "--pooling"]) {
    assert.ok(flags.has(f), f);
  }
  assert.equal(flags.has("--list-devices"), false, "a flag named inside a description is not documented by it");
});

test("the flag list comes from launch.rs and models.rs, not from their tests", () => {
  const launch = readFileSync(path.join(DESKTOP, "crates/msd-runtime/src/launch.rs"), "utf8");
  const models = readFileSync(path.join(DESKTOP, "crates/msd-runtime/src/models.rs"), "utf8");
  const flags = flagsFromRust(launch, models);
  for (const f of ["-m", "--api-key", "--host", "--port", "--no-webui", "--embeddings", "--list-devices"]) assert.ok(flags.includes(f), f);
  const synthetic = flagsFromRust('impl X { pub fn args(&self) -> Vec<String> { vec!["--real".into()] } }\n#[cfg(test)]\nmod tests { fn t() { let _ = "--test-only"; } }');
  assert.deepEqual(synthetic, ["--real"]);
  // The smoke uses the same flags msd-runtime passes for each role.
  for (const role of ["chat", "embed"]) {
    for (const f of roleArgs(role, { model: "m.gguf", port: 1, key: "k" }).filter((a) => a.startsWith("-"))) {
      assert.ok(flags.includes(f), `${role} smoke flag ${f} is not one msd-runtime passes`);
    }
  }
});

test("the pinned server files are read from server_files.rs", () => {
  const files = serverFilesFromRust(readFileSync(path.join(DESKTOP, "crates/msd-components/src/server_files.rs"), "utf8"));
  assert.ok(files.length >= 10);
  assert.ok(files.some((f) => f.name === "llama-server.exe" && f.size > 0 && /^[0-9a-f]{64}$/.test(f.sha256)));
});

test("the dependency gate classifies every import", () => {
  const imports = {
    "llama-server.exe": ["llama-server-impl.dll", "KERNEL32.dll", "api-ms-win-crt-runtime-l1-1-0.dll", "VCRUNTIME140.dll"],
    "llama-server-impl.dll": ["ggml.dll", "WS2_32.dll"],
    "ggml.dll": [],
    "ggml-vulkan.dll": ["vulkan-1.dll", "ggml.dll"],
  };
  const dir = path.join(DESKTOP, "scripts", "release"); // any folder; the gate only needs the names below
  const shipped = Object.keys(imports);
  const fakeDir = { ls: [...shipped, "vcruntime140.dll"] };
  const run = (vcredist, extra = {}) =>
    dependencyGate({
      dir,
      shipped,
      vcredist,
      importsOf: (file) => ({ ...imports, ...extra })[path.basename(file)] ?? [],
      listDir: () => fakeDir.ls,
    });
  assert.equal(isSystemDll("API-MS-WIN-CRT-HEAP-L1-1-0.DLL"), true);
  assert.equal(isSystemDll("msvcp140.dll"), false);
  assert.deepEqual(run("bundled").problems, []);
  assert.deepEqual(run("require").problems, [], "vcruntime140.dll is next to it");
  fakeDir.ls = [...shipped];
  assert.match(run("require").problems.join("\n"), /VCRUNTIME140\.dll, which is neither/);
  assert.match(run("bundled", { "ggml.dll": ["vulkan-1.dll"] }).problems.join("\n"), /ggml\.dll imports vulkan-1\.dll/, "only ggml-vulkan may need the driver DLL");
  assert.match(run("bundled", { "ggml.dll": ["cudart64_12.dll"] }).problems.join("\n"), /cudart64_12\.dll/);
  fakeDir.ls = [...shipped, "llama-common.dll"];
  assert.match(run("bundled", { "ggml.dll": ["llama-common.dll"] }).problems.join("\n"), /not a pinned server file/);
  fakeDir.ls = shipped.filter((f) => f !== "ggml.dll");
  assert.match(run("bundled").problems.join("\n"), /ggml\.dll: missing/);
});

test("the tiny GGUF has the header, keys and tensors llama.cpp reads", () => {
  const bytes = tinyGguf({ embd: 32, layers: 1 });
  assert.equal(bytes.toString("latin1", 0, 4), "GGUF");
  assert.equal(bytes.readUInt32LE(4), 3);
  assert.equal(Number(bytes.readBigUInt64LE(8)), 3 + 9);
  assert.equal(Number(bytes.readBigUInt64LE(16)), 20);
  const text = bytes.toString("latin1");
  for (const key of ["general.architecture", "llama.embedding_length", "tokenizer.ggml.tokens", "token_embd.weight", "blk.0.ffn_up.weight"]) assert.ok(text.includes(key), key);
  const { tokens, types } = tinyVocab();
  assert.equal(tokens.filter((t) => /^<0x[0-9A-F]{2}>$/.test(t)).length, 256, "byte fallback tokens");
  assert.equal(tokens.length, types.length);
  assert.ok(bytes.length < 200_000);
});
