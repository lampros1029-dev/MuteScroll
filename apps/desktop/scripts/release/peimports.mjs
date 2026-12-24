#!/usr/bin/env node
// PE import reader (ported from the wave-2 review tool): the DLL names an .exe or .dll imports,
// from its import table and its delay-load table. No dependencies; reads the file only.
//   node scripts/release/peimports.mjs <dir> [name-regex ...]
// prints "<file>: dll, dll (delay), ..." for every .exe/.dll in <dir> (or only the matching ones).
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Parses a PE image. Returns { machine, pe32plus, imports: [names], delayImports: [names] }.
 * Throws on a file that is not a PE image.
 */
export function peImports(buffer) {
  const b = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer);
  const need = (offset, size, what) => {
    if (offset < 0 || offset + size > b.length) throw new Error(`truncated PE (${what})`);
  };
  need(0, 0x40, "DOS header");
  if (b.toString("latin1", 0, 2) !== "MZ") throw new Error("not a PE file (no MZ)");
  const pe = b.readUInt32LE(0x3c);
  need(pe, 24, "PE header");
  if (b.toString("latin1", pe, pe + 4) !== "PE\0\0") throw new Error("not a PE file (no PE signature)");
  const machine = b.readUInt16LE(pe + 4);
  const sectionCount = b.readUInt16LE(pe + 6);
  const optionalSize = b.readUInt16LE(pe + 20);
  const opt = pe + 24;
  need(opt, optionalSize, "optional header");
  const magic = b.readUInt16LE(opt);
  if (magic !== 0x10b && magic !== 0x20b) throw new Error(`unknown optional header magic 0x${magic.toString(16)}`);
  const pe32plus = magic === 0x20b;
  const imageBase = pe32plus ? Number(b.readBigUInt64LE(opt + 24)) : b.readUInt32LE(opt + 28);
  const directoryCount = b.readUInt32LE(opt + (pe32plus ? 108 : 92));
  const directories = opt + (pe32plus ? 112 : 96);
  const directory = (index) =>
    index < directoryCount ? { rva: b.readUInt32LE(directories + index * 8), size: b.readUInt32LE(directories + index * 8 + 4) } : { rva: 0, size: 0 };
  const sections = [];
  const sectionTable = opt + optionalSize;
  need(sectionTable, sectionCount * 40, "section table");
  for (let i = 0; i < sectionCount; i += 1) {
    const s = sectionTable + i * 40;
    sections.push({ va: b.readUInt32LE(s + 12), virtualSize: b.readUInt32LE(s + 8), raw: b.readUInt32LE(s + 20), rawSize: b.readUInt32LE(s + 16) });
  }
  const fileOffset = (rva) => {
    for (const s of sections) {
      if (rva >= s.va && rva < s.va + Math.max(s.virtualSize, s.rawSize)) return rva - s.va + s.raw;
    }
    return -1;
  };
  const cString = (offset) => {
    if (offset < 0 || offset >= b.length) throw new Error("name outside the file");
    let end = offset;
    while (end < b.length && b[end] !== 0) end += 1;
    return b.toString("latin1", offset, end);
  };

  const imports = [];
  const importDir = directory(1);
  if (importDir.rva) {
    let d = fileOffset(importDir.rva);
    for (let guard = 0; d > 0 && guard < 4096; guard += 1, d += 20) {
      need(d, 20, "import descriptor");
      const nameRva = b.readUInt32LE(d + 12);
      if (!nameRva) break;
      imports.push(cString(fileOffset(nameRva)));
    }
  }
  const delayImports = [];
  const delayDir = directory(13);
  if (delayDir.rva) {
    let d = fileOffset(delayDir.rva);
    for (let guard = 0; d > 0 && guard < 4096; guard += 1, d += 32) {
      need(d, 32, "delay-load descriptor");
      const attributes = b.readUInt32LE(d);
      let nameRva = b.readUInt32LE(d + 4);
      if (!nameRva) break;
      // Attributes bit 0 clear: an old-style descriptor that holds VAs, not RVAs.
      if (!(attributes & 1)) nameRva -= imageBase;
      delayImports.push(cString(fileOffset(nameRva)));
    }
  }
  return { machine, pe32plus, imports, delayImports };
}

export function peImportsOfFile(file) {
  return peImports(readFileSync(file));
}

/**
 * The file version in a PE's VS_FIXEDFILEINFO ("14.52.37029.0"), or null when it has none.
 * Found by its signature 0xFEEF04BD, which the version resource puts on a 4-byte boundary.
 */
export function peFileVersion(buffer) {
  const b = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer);
  const sig = Buffer.from([0xbd, 0x04, 0xef, 0xfe]);
  for (let at = b.indexOf(sig); at >= 0; at = b.indexOf(sig, at + 1)) {
    if (at % 4 !== 0 || at + 16 > b.length) continue;
    const ms = b.readUInt32LE(at + 8);
    const ls = b.readUInt32LE(at + 12);
    return `${ms >>> 16}.${ms & 0xffff}.${ls >>> 16}.${ls & 0xffff}`;
  }
  return null;
}

/** The linker version in a PE's optional header ("14.52"), or null for a file that is not a PE. */
export function peLinkerVersion(buffer) {
  const b = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer);
  if (b.length < 0x40 || b.toString("latin1", 0, 2) !== "MZ") return null;
  const pe = b.readUInt32LE(0x3c);
  if (pe + 28 > b.length || b.toString("latin1", pe, pe + 4) !== "PE\0\0") return null;
  return `${b[pe + 26]}.${b[pe + 27]}`;
}

/** Compares dotted numeric versions ("14.44.35211.0" < "14.52"); missing parts count as 0. */
export function compareVersions(a, b) {
  const x = String(a).split(".").map(Number);
  const y = String(b).split(".").map(Number);
  for (let i = 0; i < Math.max(x.length, y.length); i += 1) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d) return d < 0 ? -1 : 1;
  }
  return 0;
}

/**
 * The oldest VC++ runtime that may sit next to the runtime. An msvcp140.dll older than 14.40
 * crashes binaries built with a newer toolset (0xC0000005 at the first std::mutex lock; seen with
 * the 14.29 redist a VS 2026 image also carries), and Microsoft requires a redist at least as new
 * as the newest toolset used. `linkerVersions` are the runtime files' PE linker versions: MSVC's
 * link.exe writes 14.<toolset> (14.52), lld writes 14.0, so only minors of 10 and up count.
 */
export const VC_RUNTIME_MIN = "14.40";
export function vcRuntimeFloor(linkerVersions) {
  let floor = VC_RUNTIME_MIN;
  for (const v of linkerVersions) {
    if (!v) continue;
    const [major, minor] = v.split(".").map(Number);
    if (major === 14 && minor >= 10 && compareVersions(v, floor) > 0) floor = `${major}.${minor}`;
  }
  return floor;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const dir = process.argv[2];
  if (!dir) {
    console.error("usage: node scripts/release/peimports.mjs <dir> [name-regex ...]");
    process.exit(2);
  }
  const only = process.argv.slice(3).map((r) => new RegExp(r, "i"));
  for (const f of readdirSync(dir).sort()) {
    if (!/\.(exe|dll)$/i.test(f)) continue;
    if (only.length && !only.some((r) => r.test(f))) continue;
    try {
      const { imports, delayImports } = peImportsOfFile(path.join(dir, f));
      console.log(`${f}: ${[...imports, ...delayImports.map((n) => `${n} (delay)`)].join(", ")}`);
    } catch (err) {
      console.log(`${f}: ERR ${err.message}`);
    }
  }
}
