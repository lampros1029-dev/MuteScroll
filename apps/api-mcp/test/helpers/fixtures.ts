import type { WorkerTranscript } from "../../src/worker/transcript-schema.js";

export function transcriptFixture(durationSeconds = 60): WorkerTranscript {
  return {
    status: "completed",
    source: {
      platform: "public",
      content_type: "video",
      title: "Demo",
      author: "Someone",
      duration_seconds: durationSeconds,
    },
    language: "en",
    method: "asr",
    transcript_text: "[00:00] Hello there",
    segments: [{ start: 0, end: 2, speaker: null, text: "Hello there" }],
    uncertain_spans: [],
    on_screen_references: [],
  };
}

/** What the worker returns for the first `transcribedSeconds` of a longer recording. */
export function partialFixture(transcribedSeconds: number, totalSeconds: number | null): WorkerTranscript {
  const base = transcriptFixture();
  return { ...base, source: { ...base.source, duration_seconds: totalSeconds }, transcribed_seconds: transcribedSeconds };
}

/** Bytes that pass the MP4 sniff (`ftyp` at offset 4). */
export function mp4Bytes(): Buffer {
  return Buffer.concat([Buffer.from([0, 0, 0, 0x18]), Buffer.from("ftypmp42"), Buffer.alloc(64)]);
}

/**
 * The first 16 bytes of real files made with ffmpeg, by file name, padded so they read like a file.
 * The Python tests read whole generated files in the same formats (workers/media/tests/test_audio_formats.py).
 */
export const AUDIO_HEADS = {
  "note.ogg": "4f67675300020000000000000000da1e",
  "note.oga": "4f67675300020000000000000000788f",
  "note.opus": "4f67675300020000000000000000b26c",
  "take.flac": "664c6143000000221200120000012900",
  "memo.aac": "fff15040213ffcde02004c6176633632",
  "narrow.amr": "2321414d520a3c2403b7501063c7e8cc",
  "wide.amr": "2321414d522d57420a44fbce5602bed1",
  "bare.mp3": "fffb50c400000a2c432e559480018115",
  "memo.m4a": "0000001c667479704d34412000000200",
  "take.wav": "5249464656b1020057415645666d7420",
} as const;

export function audioBytes(name: keyof typeof AUDIO_HEADS): Buffer {
  return Buffer.concat([Buffer.from(AUDIO_HEADS[name], "hex"), Buffer.alloc(64)]);
}

/** An ID3v2.4 tag with `size` bytes of content, followed by `body`. */
export function behindId3(body: Buffer, size = 300): Buffer {
  const header = Buffer.from([0x49, 0x44, 0x33, 4, 0, 0, 0, 0, size >> 7, size & 0x7f]);
  return Buffer.concat([header, Buffer.alloc(size), body]);
}

export function sampleUrl(id = "video"): string {
  return `https://example.com/video/${id}`;
}
