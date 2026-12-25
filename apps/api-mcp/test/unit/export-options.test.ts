import { describe, expect, it } from "vitest";

import { EXPORT_FORMATS, renderExport, type ExportFormat } from "../../src/export/formatters.js";
import type { Transcription, TranscriptionSegment } from "../../src/export/model.js";
import { DEFAULT_EXPORT_OPTIONS, parseExportOptions, type ExportOptions } from "../../src/export/options.js";
import { unzip } from "../helpers/unzip.js";

/** The transcript behind the recorded files below. */
const RECORDED: Transcription = {
  metadata: { platform: "public", content_type: "video", title: "Q3 *plan*  & <notes>", author: "Ann_B", duration_seconds: 3700 },
  language: "en",
  method: "asr",
  transcript_text: "[00:00:00] Speaker 1: Pay $10.50 & go\n[00:00:04] Speaker 2: Item  #42 <now>\n[01:01:01] Done.",
  segments: [
    { start: 0, end: 3.5, speaker: "Speaker 1", text: "Pay $10.50 & go" },
    { start: 4.2, end: 6, speaker: "Speaker 2", text: "Item  #42 <now>" },
    { start: 3661.9, end: 3663, speaker: null, text: "Done." },
  ],
  uncertain_spans: [{ start: 4.2, end: 5, text: "#42", reason: "low_confidence" }],
  on_screen_references: [],
  credits_charged: 7,
  partial: null,
};

function render(format: ExportFormat, options: Partial<ExportOptions> = {}, overrides: Partial<Transcription> = {}): string {
  return renderExport(format, { ...RECORDED, ...overrides }, { ...DEFAULT_EXPORT_OPTIONS, ...options }).body;
}

function segment(start: number, end: number, text: string, speaker: string | null = null): TranscriptionSegment {
  return { start, end, speaker, text };
}

/** The body as paragraphs, without times or details. */
function paragraphs(segments: readonly TranscriptionSegment[], options: Partial<ExportOptions> = {}): string[] {
  return render("txt", { layout: "paragraphs", timestamps: false, ...options }, { segments }).trimEnd().split("\n\n");
}

describe("parseExportOptions", () => {
  const parse = (query: string) => parseExportOptions(new URLSearchParams(query));

  it("gives today's behaviour when no option is sent", () => {
    expect(parse("")).toEqual({ ok: true, options: DEFAULT_EXPORT_OPTIONS });
    expect(parse("format=md&other=1")).toEqual({ ok: true, options: DEFAULT_EXPORT_OPTIONS });
    expect(DEFAULT_EXPORT_OPTIONS).toEqual({ timestamps: true, layout: "lines", details: "default", speakers: true });
  });

  it("reads every option", () => {
    expect(parse("timestamps=off&layout=paragraphs&details=on&speakers=off")).toEqual({
      ok: true,
      options: { timestamps: false, layout: "paragraphs", details: "on", speakers: false },
    });
    expect(parse("timestamps=on&layout=lines&details=off&speakers=on")).toEqual({
      ok: true,
      options: { timestamps: true, layout: "lines", details: "off", speakers: true },
    });
  });

  it.each([
    ["timestamps", "false", ["on", "off"]],
    ["timestamps", "", ["on", "off"]],
    ["layout", "Lines", ["lines", "paragraphs"]],
    ["details", "default", ["on", "off"]],
    ["speakers", "0", ["on", "off"]],
  ])("names the parameter for %s=%s", (parameter, value, allowed) => {
    expect(parse(`${parameter}=${value}`)).toEqual({ ok: false, parameter, allowed });
  });
});

describe("exports without options", () => {
  // Recorded from the exporter as it was before options existed. These must not change.
  const files: Record<"txt" | "md" | "srt" | "vtt", string> = {
    txt: "[00:00:00] Speaker 1: Pay $10.50 & go\n[00:00:04] Speaker 2: Item  #42 <now>\n[01:01:01] Done.\n",
    md: "# Q3 \\*plan\\* & \\<notes\\>\n\npublic video · by Ann\\_B · language en · method asr · duration 01:01:40\n\n[00:00:00] Speaker 1: Pay $10.50 & go\n\n[00:00:04] Speaker 2: Item #42 <now>\n\n[01:01:01] Done.\n",
    srt: "1\n00:00:00,000 --> 00:00:03,500\nSpeaker 1: Pay $10.50 & go\n\n2\n00:00:04,200 --> 00:00:06,000\nSpeaker 2: Item #42 <now>\n\n3\n01:01:01,900 --> 01:01:03,000\nDone.\n",
    vtt: "WEBVTT\n\n00:00:00.000 --> 00:00:03.500\nSpeaker 1: Pay $10.50 &amp; go\n\n00:00:04.200 --> 00:00:06.000\nSpeaker 2: Item #42 &lt;now&gt;\n\n01:01:01.900 --> 01:01:03.000\nDone.\n",
  };
  const documentXml = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Q3 *plan*  &amp; &lt;notes&gt;</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/></w:rPr><w:t xml:space="preserve">[00:00:00]</w:t></w:r><w:r><w:t xml:space="preserve"> Speaker 1: Pay $10.50 &amp; go</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/></w:rPr><w:t xml:space="preserve">[00:00:04]</w:t></w:r><w:r><w:t xml:space="preserve"> Speaker 2: Item  #42 &lt;now&gt;</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/></w:rPr><w:t xml:space="preserve">[01:01:01]</w:t></w:r><w:r><w:t xml:space="preserve"> Done.</w:t></w:r></w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
    </w:sectPr>
  </w:body>
</w:document>
`;

  it.each(["txt", "md", "srt", "vtt"] as const)("writes the same %s file as before", (format) => {
    expect(renderExport(format, RECORDED).body).toBe(files[format]);
  });

  it("writes the same Word document as before", () => {
    expect(unzip(renderExport("docx", RECORDED).body).get("word/document.xml")?.toString("utf8")).toBe(documentXml);
  });

  it("adds only `partial` to the JSON file", () => {
    const { partial: _partial, ...before } = RECORDED;
    expect(renderExport("json", RECORDED).body).toBe(`${JSON.stringify(before, null, 2).slice(0, -2)},\n  "partial": null\n}\n`);
  });

  it("keeps blank Markdown lines and odd worker text as they were", () => {
    const segments = [segment(0, 1, "  "), segment(1, 2, "- a\n b")];
    expect(render("md", {}, { segments })).toMatch(/\n\n\[00:00:00\] \n\n\[00:00:01\] - a b\n$/);
  });

  it("treats the default values sent by name as no option at all", () => {
    const parsed = parseExportOptions(new URLSearchParams("timestamps=on&layout=lines&speakers=on"));
    if (!parsed.ok) throw new Error("the default values were refused");
    for (const format of EXPORT_FORMATS) {
      expect(renderExport(format, RECORDED, parsed.options)).toEqual(renderExport(format, RECORDED));
    }
    expect(render("txt", { details: "off" })).toBe(files.txt);
    expect(render("md", { details: "on" })).toBe(files.md);
  });
});

describe("timestamps off", () => {
  it("leaves the times out of txt and Markdown and keeps the speakers", () => {
    expect(render("txt", { timestamps: false })).toBe("Speaker 1: Pay $10.50 & go\nSpeaker 2: Item #42 <now>\nDone.\n");
    expect(render("md", { timestamps: false, details: "off" })).toBe("Speaker 1: Pay $10.50 & go\n\nSpeaker 2: Item #42 <now>\n\nDone.\n");
  });

  it("drops lines with no words, which would be empty without a time", () => {
    const segments = [segment(0, 1, "One"), segment(1, 2, "  "), segment(2, 3, "Two")];
    expect(render("txt", { timestamps: false }, { segments })).toBe("One\nTwo\n");
    expect(render("md", { timestamps: false, details: "off" }, { segments })).toBe("One\n\nTwo\n");
  });

  it("strips only a leading label when there are no segments", () => {
    const transcript_text = "[00:05] At [00:10] we left\n[01:02:03] [note] 7\nNo label [00:11]\n[1:2] odd";
    const expected = "At [00:10] we left\n[note] 7\nNo label [00:11]\n[1:2] odd\n";
    expect(render("txt", { timestamps: false }, { segments: [], transcript_text })).toBe(expected);
    expect(render("md", { timestamps: false, details: "off" }, { segments: [], transcript_text })).toBe(expected);
  });

  it("keeps words that look like Markdown blocks as words", () => {
    // Without a time in front, a renderer would drop these markers or renumber "7." after "5.".
    const segments = ["5. Five", "7. Seven", ">> Hello", "- Hi", "# 1 pick", "---", "-5 degrees", "#1 pick", "3.5 metres"].map((text, i) => segment(i, i + 1, text));
    expect(render("md", { timestamps: false, details: "off" }, { segments }).trimEnd().split("\n\n")).toEqual([
      "5\\. Five", "7\\. Seven", "\\>> Hello", "\\- Hi", "\\# 1 pick", "\\---", "-5 degrees", "#1 pick", "3.5 metres",
    ]);
    expect(render("txt", { timestamps: false }, { segments })).toContain("5. Five\n7. Seven\n>> Hello\n");
  });

  it("keeps a line that starts like HTML, and the lines after it", () => {
    const segments = ["<!-- so it begins", "Then this.", "<3 you"].map((text, i) => segment(i, i + 1, text));
    expect(render("md", { timestamps: false, details: "off" }, { segments })).toBe("\\<!-- so it begins\n\nThen this.\n\n\\<3 you\n");
  });

  it("leaves characters that XML does not allow out of a Word document", () => {
    const xml = unzip(renderExport("docx", { ...RECORDED, metadata: { ...RECORDED.metadata, title: "a\uFFFEb\uFFFFc" } }).body).get("word/document.xml")?.toString("utf8");
    expect(xml).toContain(">abc<");
  });

  it("keeps a line that starts with a name in brackets", () => {
    // Read as a link or footnote definition, the whole line would vanish.
    const segments = ["[Maria]: Yes.", "[Maria]: Yes, I agree.", "[^1]: 1986", "[a\\]b]: Yes.", "[music] Hello", "Then [Maria]: no"].map((text, i) => segment(i, i + 1, text));
    expect(render("md", { timestamps: false, details: "off" }, { segments }).trimEnd().split("\n\n")).toEqual([
      "\\[Maria]: Yes.", "\\[Maria]: Yes, I agree.", "\\[^1]: 1986", "\\[a\\]b]: Yes.", "[music] Hello", "Then [Maria]: no",
    ]);
    expect(render("md", { timestamps: false, details: "off", layout: "paragraphs" }, { segments: segments.slice(0, 2) })).toBe("\\[Maria]: Yes. [Maria]: Yes, I agree.\n");
    expect(render("txt", { timestamps: false }, { segments })).toContain("[Maria]: Yes.\n[Maria]: Yes, I agree.\n");
  });
});

describe("speakers off", () => {
  it("leaves the labels out of txt, Markdown and subtitles", () => {
    expect(render("txt", { speakers: false })).toBe("[00:00:00] Pay $10.50 & go\n[00:00:04] Item #42 <now>\n[01:01:01] Done.\n");
    for (const format of ["txt", "md", "srt", "vtt"] as const) expect(render(format, { speakers: false })).not.toContain("Speaker");
    expect(render("srt", { speakers: false })).toContain("00:00:00,000 --> 00:00:03,500\nPay $10.50 & go\n");
  });
});

describe("options that do not apply", () => {
  it.each(["srt", "vtt"] as const)("keeps times and cues in %s", (format) => {
    expect(render(format, { timestamps: false, layout: "paragraphs", details: "on" })).toBe(render(format));
  });

  it("never changes JSON", () => {
    expect(render("json", { timestamps: false, layout: "paragraphs", details: "off", speakers: false })).toBe(render("json"));
  });
});

describe("details", () => {
  it("puts a title line and a facts line above txt, without Markdown escaping", () => {
    expect(render("txt", { details: "on" })).toBe(
      "Q3 *plan* & <notes>\npublic video · by Ann_B · language en · method asr · duration 01:01:40\n\n" +
        "[00:00:00] Speaker 1: Pay $10.50 & go\n[00:00:04] Speaker 2: Item  #42 <now>\n[01:01:01] Done.\n",
    );
  });

  it("names an untitled transcript, and keeps the facts on one line", () => {
    const metadata = { ...RECORDED.metadata, title: null, author: "Ann\nB" };
    expect(render("txt", { details: "on" }, { metadata }).split("\n").slice(0, 3)).toEqual([
      "Transcript",
      "public video · by Ann B · language en · method asr · duration 01:01:40",
      "",
    ]);
  });

  it("says how much of the recording a partial transcript covers", () => {
    const metadata = { ...RECORDED.metadata, duration_seconds: 8043 };
    const partial = { transcribed_seconds: 600, total_seconds: 8043, limited_by: "length" } as const;
    const facts = "method asr · duration 02:14:03 · first 00:10:00 of 02:14:03\n\n";
    expect(render("md", {}, { metadata, partial })).toContain(facts);
    expect(render("txt", { details: "on" }, { metadata, partial })).toContain(facts);
  });

  it("does not pass off the end of a partial transcript as the length of the recording", () => {
    const metadata = { ...RECORDED.metadata, duration_seconds: null };
    const partial = { transcribed_seconds: 600, total_seconds: null, limited_by: "credits" } as const;
    expect(render("md", {}, { metadata, partial })).toContain("method asr · first 00:10:00\n\n");
    expect(render("md", {}, { metadata })).toContain("method asr · duration 01:01:03\n\n");
  });
});

describe("paragraphs", () => {
  it("joins lines with one space, with the first line's time and one speaker label", () => {
    const segments = [segment(5, 6, " We sold ", "Speaker 1"), segment(6, 7, "1,200\n units", "Speaker 1"), segment(7, 8, "Really?", "Speaker 2")];
    expect(render("txt", { layout: "paragraphs" }, { segments })).toBe("[00:00:05] Speaker 1: We sold 1,200 units\n\n[00:00:07] Speaker 2: Really?\n");
    expect(render("md", { layout: "paragraphs", details: "off" }, { segments })).toBe("[00:00:05] Speaker 1: We sold 1,200 units\n\n[00:00:07] Speaker 2: Really?\n");
  });

  it("starts a new paragraph when the speaker changes, even with labels off", () => {
    expect(paragraphs([segment(0, 1, "Hi", "Speaker 1"), segment(1, 2, "Yes", "Speaker 2")], { speakers: false })).toEqual(["Hi", "Yes"]);
  });

  it("starts a new paragraph after a silence of two seconds, not less", () => {
    expect(paragraphs([segment(0, 1.1, "a"), segment(3.1, 4, "b")])).toEqual(["a", "b"]);
    expect(paragraphs([segment(0, 1.1, "a"), segment(3.09, 4, "b")])).toEqual(["a b"]);
  });

  it("skips lines with no words", () => {
    expect(paragraphs([segment(0, 1, "a"), segment(1, 2, " "), segment(2, 3, "b")])).toEqual(["a b"]);
  });

  it.each([".", "!", "?", "…", ";", "·", "\u037e", "\u0387", '."', "?»", ".)", "!”"])("ends a long paragraph after a sentence ending in %s", (end) => {
    const long = `${"x".repeat(500 - end.length)}${end}`;
    expect(paragraphs([segment(0, 1, long), segment(1, 2, "Next")])).toEqual([long, "Next"]);
    expect(paragraphs([segment(0, 1, long.slice(1)), segment(1, 2, "Next")])).toEqual([`${long.slice(1)} Next`]);
  });

  it("waits for a sentence end, but ends at 1200 characters in any case", () => {
    expect(paragraphs([segment(0, 1, "x".repeat(1199)), segment(1, 2, "Next")])).toHaveLength(1);
    expect(paragraphs([segment(0, 1, "x".repeat(1200)), segment(1, 2, "Next")])).toHaveLength(2);
  });

  it("changes nothing but whitespace over a long transcript", () => {
    const segments = Array.from({ length: 400 }, (_, i) => segment(i, i + 1, `Line ${i} costs $${i}.50${i % 7 === 0 ? "." : ","}`));
    const made = paragraphs(segments);
    expect(made.length).toBeGreaterThan(5);
    expect(made.join(" ")).toBe(segments.map((item) => item.text).join(" "));
  });

  it("keeps unsegmented text in its own lines", () => {
    expect(render("txt", { layout: "paragraphs" }, { segments: [] })).toBe(render("txt"));
  });
});
