import { describe, expect, it } from "vitest";

import { Readable } from "node:stream";

import { acceptUpload } from "../../src/upload/accept.js";
import {
  ACCEPTED_FORMATS,
  ALLOWED_EXTENSIONS,
  containerMatchesExtension,
  extensionOf,
  familyBehindId3,
  id3TagLength,
  isAllowedMimeType,
  sniffContainer,
} from "../../src/upload/media-types.js";
import { UploadTokenStore } from "../../src/upload/tokens.js";
import { AUDIO_HEADS, audioBytes, behindId3, mp4Bytes } from "../helpers/fixtures.js";

function tokens(ttlMs = 1000) {
  let clock = 0;
  let counter = 0;
  const store = new UploadTokenStore({
    ttlMs,
    now: () => clock,
    newToken: () => `tok-${(counter += 1)}`,
  });
  return { store, advance: (ms: number) => (clock += ms) };
}

describe("UploadTokenStore single-use rules", () => {
  it("lets one lease through, consumes it, and then reports used", () => {
    const { store } = tokens();
    const token = store.issue("job_1");
    expect(store.acquire(token)).toEqual({ ok: true, jobId: "job_1" });
    expect(store.acquire(token)).toEqual({ ok: false, reason: "busy" });
    store.complete(token);
    expect(store.acquire(token)).toEqual({ ok: false, reason: "used" });
    expect(store.peek(token)).toBe("used");
  });

  it("returns a leased token to open after a client-side rejection", () => {
    const { store } = tokens();
    const token = store.issue("job_1");
    store.acquire(token);
    store.release(token);
    expect(store.peek(token)).toBe("open");
    expect(store.acquire(token).ok).toBe(true);
  });

  it("expires tokens after the TTL", () => {
    const { store, advance } = tokens(1000);
    const token = store.issue("job_1");
    advance(999);
    expect(store.acquire(token).ok).toBe(true);
    store.release(token);
    advance(2);
    expect(store.acquire(token)).toEqual({ ok: false, reason: "unknown" });
  });

  it("treats an unknown token as unknown, never as valid", () => {
    const { store } = tokens();
    expect(store.acquire("nope")).toEqual({ ok: false, reason: "unknown" });
    expect(store.peek("nope")).toBe("unknown");
  });

  it("marks every link for a job as used when the job is re-queued or a new link replaces it", () => {
    const { store } = tokens();
    const token = store.issue("job_1");
    store.revokeForJob("job_1");
    expect(store.acquire(token)).toEqual({ ok: false, reason: "used" });
    const other = store.issue("job_2");
    expect(store.acquire(other).ok).toBe(true);
  });

  it("renews the job's unused link with a fresh lifetime, and nothing once it is used or gone", () => {
    const { store, advance } = tokens(1000);
    const token = store.issue("job_1");
    store.issue("job_2");
    advance(900);
    expect(store.renew("job_1")).toBe(token);
    advance(900);
    expect(store.peek(token)).toBe("open");
    store.acquire(token);
    expect(store.renew("job_1")).toBeUndefined(); // an upload that may have stalled never blocks a new link
    expect(store.peek(token)).toBe("leased");
    store.release(token);
    expect(store.renew("job_1")).toBe(token);
    store.complete(token);
    expect(store.renew("job_1")).toBeUndefined();
    expect(store.renew("job_2")).toBeUndefined(); // expired
  });

  it("generates URL-safe tokens by default", () => {
    const store = new UploadTokenStore({ ttlMs: 1000, now: () => 0 });
    const token = store.issue("job_1");
    expect(token).toMatch(/^[A-Za-z0-9_-]{32,}$/);
  });
});

describe("upload file rules", () => {
  it("takes only the validated extension from a client file name", () => {
    expect(extensionOf("Holiday Clip.MP4")).toBe("mp4");
    expect(extensionOf("../../etc/passwd.mp3")).toBe("mp3");
    expect(extensionOf("script.exe")).toBeNull();
    expect(extensionOf("noextension")).toBeNull();
    expect(extensionOf("")).toBeNull();
  });

  it("accepts the PRD 6 MIME types and the empty / octet-stream fallback", () => {
    expect(isAllowedMimeType("video/mp4")).toBe(true);
    expect(isAllowedMimeType("Audio/MPEG; charset=binary")).toBe(true);
    expect(isAllowedMimeType("")).toBe(true);
    expect(isAllowedMimeType(undefined)).toBe(true);
    expect(isAllowedMimeType("text/html")).toBe(false);
    expect(isAllowedMimeType("application/x-msdownload")).toBe(false);
  });

  it("sniffs the container from magic bytes, not from the name", () => {
    expect(sniffContainer(mp4Bytes())).toBe("iso-bmff");
    expect(sniffContainer(new Uint8Array([0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0]))).toBe("ebml-webm");
    expect(sniffContainer(Buffer.from("ID3\x04\x00"))).toBe("mpeg-audio");
    expect(sniffContainer(new Uint8Array([0xff, 0xfb, 0x90, 0x00]))).toBe("mpeg-audio");
    expect(sniffContainer(Buffer.from("RIFF\x00\x00\x00\x00WAVEfmt "))).toBe("riff-wave");
    expect(sniffContainer(Buffer.from("MZ\x90\x00 this is an executable"))).toBeNull();
    expect(sniffContainer(new Uint8Array([]))).toBeNull();
  });

  it("requires the sniffed container to match the extension", () => {
    expect(containerMatchesExtension("mp4", "iso-bmff")).toBe(true);
    expect(containerMatchesExtension("m4a", "iso-bmff")).toBe(true);
    expect(containerMatchesExtension("mp3", "iso-bmff")).toBe(false);
    expect(containerMatchesExtension("mp4", "mpeg-audio")).toBe(false);
    expect(containerMatchesExtension("webm", "ebml-webm")).toBe(true);
    expect(containerMatchesExtension("wav", "mpeg-audio")).toBe(false);
  });
});

describe("audio files", () => {
  const FAMILY = {
    "note.ogg": "ogg",
    "note.oga": "ogg",
    "note.opus": "ogg",
    "take.flac": "flac",
    "memo.aac": "adts-aac",
    "narrow.amr": "amr",
    "wide.amr": "amr",
    "bare.mp3": "mpeg-audio",
    "memo.m4a": "iso-bmff",
    "take.wav": "riff-wave",
  } as const satisfies Record<keyof typeof AUDIO_HEADS, string>;
  const names = Object.keys(FAMILY) as Array<keyof typeof FAMILY>;

  function accept(fileName: string, body: Buffer, contentType?: string) {
    return acceptUpload({ body: Readable.from([body]), fileName, contentType, contentLength: body.length, maxBytes: 1024 * 1024 });
  }

  it.each(names)("sniffs and accepts the real first bytes of %s", async (name) => {
    expect(sniffContainer(audioBytes(name))).toBe(FAMILY[name]);
    const accepted = await accept(name, audioBytes(name));
    expect(accepted.ok).toBe(true);
    if (accepted.ok) await accepted.staged.cleanup();
  });

  it("tells AAC frames from MPEG audio frames by the layer bits", () => {
    for (const second of [0xf0, 0xf1, 0xf8, 0xf9]) expect(sniffContainer(new Uint8Array([0xff, second]))).toBe("adts-aac");
    for (const second of [0xfb, 0xfa, 0xf3, 0xf2, 0xe3, 0xfd]) expect(sniffContainer(new Uint8Array([0xff, second]))).toBe("mpeg-audio");
    expect(sniffContainer(new Uint8Array([0xff, 0xe0]))).toBeNull(); // reserved layer, and not a full ADTS sync
    expect(sniffContainer(new Uint8Array([0xff, 0xd8]))).toBeNull(); // JPEG
  });

  it("looks past an ID3 tag to tell mp3, aac and flac apart", async () => {
    expect(id3TagLength(behindId3(Buffer.alloc(0), 300))).toBe(310);
    expect(id3TagLength(Buffer.from([0x49, 0x44, 0x33, 4, 0, 0x10, 0, 0, 2, 0]))).toBe(10 + 256 + 10);
    expect(id3TagLength(mp4Bytes())).toBeNull();
    expect(familyBehindId3(new Uint8Array([]))).toBe("mpeg-audio");

    const cases: Array<[string, Buffer, boolean]> = [
      ["a.mp3", behindId3(audioBytes("bare.mp3")), true],
      ["a.aac", behindId3(audioBytes("memo.aac")), true],
      ["a.flac", behindId3(audioBytes("take.flac")), true],
      ["a.mp3", behindId3(Buffer.alloc(64)), true], // padding after the tag, common in MP3 files
      ["a.mp3", behindId3(audioBytes("memo.aac")), true],
      ["a.aac", behindId3(behindId3(audioBytes("memo.aac"))), true], // two tags in a row
      ["a.flac", behindId3(behindId3(audioBytes("take.flac"))), true],
      ["a.flac", behindId3(audioBytes("bare.mp3")), false],
      ["a.mp4", behindId3(mp4Bytes()), false],
    ];
    for (const [name, body, ok] of cases) {
      const accepted = await accept(name, body);
      expect([name, accepted.ok]).toEqual([name, ok]);
      if (accepted.ok) await accepted.staged.cleanup();
    }
  });

  it("accepts AAC named .mp3, and the other containers a .aac file is written in", async () => {
    const cases: Array<[string, Buffer]> = [
      ["a.mp3", audioBytes("memo.aac")],
      ["a.aac", audioBytes("memo.m4a")],
      ["a.aac", audioBytes("bare.mp3")],
    ];
    for (const [name, body] of cases) {
      const accepted = await accept(name, body);
      expect([name, accepted.ok]).toEqual([name, true]);
      if (accepted.ok) await accepted.staged.cleanup();
    }
  });

  it("refuses an audio extension whose bytes are another format", async () => {
    for (const [name, bytes] of [["a.ogg", "bare.mp3"], ["a.mp3", "memo.m4a"], ["a.aac", "take.wav"], ["a.flac", "note.ogg"], ["a.amr", "take.wav"]] as const) {
      expect(await accept(name, audioBytes(bytes))).toEqual({ ok: false, reason: "unsupported_type" });
    }
  });

  it.each([
    "audio/ogg", "video/ogg", "application/ogg", "audio/ogg; codecs=opus", "audio/opus", "audio/flac", "audio/x-flac", "audio/aac", "audio/aacp",
    "audio/x-aac", "audio/vnd.dlna.adts", "audio/amr", "audio/AMR", "audio/3gpp", "audio/webm", "audio/vnd.wave", "audio/x-m4a",
  ])("accepts the declared type %s", (type) => {
    expect(isAllowedMimeType(type)).toBe(true);
  });

  it("names every accepted format except OGA, which is OGG", () => {
    for (const extension of ALLOWED_EXTENSIONS) {
      if (extension !== "oga") expect(ACCEPTED_FORMATS.toLowerCase()).toContain(extension);
    }
  });
});
