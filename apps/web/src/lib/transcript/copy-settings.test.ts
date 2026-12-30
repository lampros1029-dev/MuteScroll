import { describe, expect, it } from "vitest";

import type { Transcription, TranscriptSegment } from "../api/types";

import { buildMarkdown, buildPlainText } from "./markdown";
import { MAX_PARAGRAPH_CHARS, paragraphsOf, PARAGRAPH_CHARS } from "./paragraphs";

const FACTS = "Platform: Public video · Author: @creator · Duration: 1:14 · Language: English · Method: Speech recognition";

function segment(start: number, end: number, text: string, speaker: string | null = null): TranscriptSegment {
  return { start, end, speaker, text };
}

function sample(overrides: Partial<Transcription> = {}): Transcription {
  return {
    metadata: { platform: "public", content_type: "video", title: "Hooks", author: "@creator", duration_seconds: 74 },
    language: "en",
    method: "asr",
    transcript_text: "[00:00] A: Hello $10.\n[00:07] A: Then  more.\n[00:15] B: Hi",
    segments: [
      segment(0, 7.5, "Hello $10.", "SPEAKER_0"),
      segment(7.5, 15.2, "Then  more.", "SPEAKER_0"),
      segment(15.2, 30, "Hi", "SPEAKER_1"),
    ],
    uncertain_spans: [],
    on_screen_references: [],
    credits_charged: 1,
    ...overrides,
  };
}

describe("copied text settings", () => {
  it("drops the timestamps and keeps the speaker labels", () => {
    expect(buildPlainText(sample(), { timestamps: false })).toBe("Speaker 1: Hello $10.\nSpeaker 1: Then  more.\nSpeaker 2: Hi");
  });

  it("drops the speaker labels and keeps the timestamps", () => {
    expect(buildPlainText(sample(), { speakers: false })).toBe("[00:00] Hello $10.\n[00:07] Then  more.\n[00:15] Hi");
  });

  it("joins lines into paragraphs with the time and speaker of the first line", () => {
    expect(buildPlainText(sample(), { layout: "paragraphs" })).toBe("[00:00] Speaker 1: Hello $10. Then more.\n\n[00:15] Speaker 2: Hi");
    expect(buildPlainText(sample(), { layout: "paragraphs", timestamps: false, speakers: false })).toBe("Hello $10. Then more.\n\nHi");
  });

  it("puts the title and the facts above plain text without Markdown marks", () => {
    expect(buildPlainText(sample(), { details: true })).toBe(`Hooks\n${FACTS}\n\n${sample().transcript_text}`);
  });

  it("applies the same settings to Markdown", () => {
    expect(buildMarkdown(sample(), { timestamps: false, layout: "paragraphs" })).toBe(
      `# Hooks\n\n${FACTS}\n\nSpeaker 1: Hello $10. Then more.\n\nSpeaker 2: Hi\n`,
    );
    expect(buildMarkdown(sample(), { details: false, speakers: false })).toBe("[00:00] Hello $10.\n[00:07] Then  more.\n[00:15] Hi\n");
  });

  it("keeps a line that starts with a number or a dash from being read as a Markdown list", () => {
    const segments = [segment(0, 1, "7. Pay $10."), segment(1, 2, "- 5 euros"), segment(2, 3, "2026 was 10% up")];
    expect(buildMarkdown(sample({ segments }), { timestamps: false, details: false })).toBe("7\\. Pay $10.\n\\- 5 euros\n2026 was 10% up\n");
    expect(buildPlainText(sample({ segments }), { timestamps: false })).toBe("7. Pay $10.\n- 5 euros\n2026 was 10% up");
  });

  it("keeps a line that starts with a name in brackets from being read as a link or footnote definition", () => {
    const segments = [segment(0, 1, "[Maria]: Yes."), segment(1, 2, "[^1]: 1986"), segment(2, 3, "[Music] so [he]: no"), segment(3, 4, "<!-- so")];
    const escaped = ["\\[Maria]: Yes.", "\\[^1]: 1986", "[Music] so [he]: no", "\\<!-- so"];
    expect(buildMarkdown(sample({ segments }), { timestamps: false, details: false })).toBe(`${escaped.join("\n")}\n`);
    expect(buildMarkdown(sample({ segments: segments.slice(0, 1) }), { details: false })).toBe("[00:00] [Maria]: Yes.\n");
    expect(buildPlainText(sample({ segments }), { timestamps: false })).toBe("[Maria]: Yes.\n[^1]: 1986\n[Music] so [he]: no\n<!-- so");
  });

  it("strips only a leading time label when there are no segments", () => {
    const text = "[00:00] At [00:05] he said 10:30\n[01:02:03] Next\n[note] kept";
    const plain = sample({ segments: [], transcript_text: text });
    const stripped = "At [00:05] he said 10:30\nNext\n[note] kept";
    expect(buildPlainText(plain, { timestamps: false })).toBe(stripped);
    expect(buildPlainText(plain, { timestamps: false, layout: "paragraphs", speakers: false })).toBe(stripped);
    expect(buildMarkdown(plain, { timestamps: false, details: false })).toBe(`${stripped}\n`);
    expect(buildPlainText(plain)).toBe(text);
  });

  it("says how much of the recording a partial transcript covers", () => {
    const partial = { transcribed_seconds: 600, total_seconds: 8043, limited_by: "length", can_continue: false } as const;
    const metadata = { ...sample().metadata, duration_seconds: 8043 };
    expect(buildMarkdown(sample({ partial, metadata }))).toContain("Duration: 2:14:03 · Transcribed: first 10:00 of 2:14:03 · Language");
    const unknown = buildMarkdown(
      sample({ partial: { ...partial, total_seconds: null }, metadata: { ...metadata, duration_seconds: null } }),
    );
    expect(unknown).toContain("Author: @creator · Transcribed: first 10:00 · Language");
    expect(unknown).not.toContain("Duration:");
  });
});

describe("paragraph rule", () => {
  const texts = (segments: readonly TranscriptSegment[]): string[] => paragraphsOf(segments).map((paragraph) => paragraph.text);

  it("starts a paragraph after a silence of two seconds, and not before", () => {
    expect(texts([segment(0, 1.1, "a"), segment(3.1, 4, "b"), segment(5.9, 6, "c")])).toEqual(["a", "b c"]);
  });

  it("starts a paragraph at a sentence end once it is long enough", () => {
    const long = "x".repeat(PARAGRAPH_CHARS - 1);
    expect(texts([segment(0, 1, `${long}.`), segment(1, 2, "b")])).toHaveLength(2);
    expect(texts([segment(0, 1, `${long}y`), segment(1, 2, "b")])).toHaveLength(1);
    expect(texts([segment(0, 1, `${long.slice(1)}.`), segment(1, 2, "b")])).toHaveLength(1);
  });

  it("knows Greek sentence ends and closing quotes", () => {
    const long = "λ".repeat(PARAGRAPH_CHARS);
    for (const end of [";", "\u037e", "·", "…", "!", "?", ".»", ".\")"]) {
      expect(texts([segment(0, 1, `${long}${end}`), segment(1, 2, "β")])).toHaveLength(2);
    }
    expect(texts([segment(0, 1, `${long},`), segment(1, 2, "β")])).toHaveLength(1);
  });

  it("starts a paragraph at the hard limit without a sentence end", () => {
    const words = Array.from({ length: 30 }, (_, index) => segment(index, index + 1, "y".repeat(99)));
    const result = texts(words);
    expect(result.length).toBeGreaterThan(1);
    expect(Math.max(...result.map((text) => text.length))).toBeLessThanOrEqual(MAX_PARAGRAPH_CHARS + 100);
    expect(result.join(" ")).toBe(words.map((word) => word.text).join(" "));
  });

  it("skips empty segments and never loses words", () => {
    expect(texts([segment(0, 1, " one "), segment(1, 2, "  "), segment(2, 3, "two\nthree")])).toEqual(["one two three"]);
    expect(paragraphsOf([])).toEqual([]);
  });
});
