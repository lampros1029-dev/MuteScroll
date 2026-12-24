import { crc32, inflateRawSync } from "node:zlib";

import { expect } from "vitest";

/** Opens a ZIP given as a Latin-1 string (one character per byte), checking headers and checksums on the way. */
export function unzip(body: string): Map<string, Buffer> {
  const zip = Buffer.from(body, "latin1");
  const eocd = zip.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  expect(eocd).toBeGreaterThanOrEqual(0);
  const count = zip.readUInt16LE(eocd + 10);
  let central = zip.readUInt32LE(eocd + 16);
  const files = new Map<string, Buffer>();
  for (let index = 0; index < count; index += 1) {
    expect(zip.readUInt32LE(central)).toBe(0x02014b50);
    const method = zip.readUInt16LE(central + 10);
    const checksum = zip.readUInt32LE(central + 16);
    const compressedSize = zip.readUInt32LE(central + 20);
    const nameLength = zip.readUInt16LE(central + 28);
    const extraLength = zip.readUInt16LE(central + 30);
    const commentLength = zip.readUInt16LE(central + 32);
    const localOffset = zip.readUInt32LE(central + 42);
    const name = zip.subarray(central + 46, central + 46 + nameLength).toString("utf8");
    expect(zip.readUInt32LE(localOffset)).toBe(0x04034b50);
    const localNameLength = zip.readUInt16LE(localOffset + 26);
    const localExtraLength = zip.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLength + localExtraLength;
    const compressed = zip.subarray(dataStart, dataStart + compressedSize);
    const raw = method === 0 ? Buffer.from(compressed) : inflateRawSync(compressed);
    expect(crc32(raw) >>> 0).toBe(checksum);
    files.set(name, raw);
    central += 46 + nameLength + extraLength + commentLength;
  }
  return files;
}
