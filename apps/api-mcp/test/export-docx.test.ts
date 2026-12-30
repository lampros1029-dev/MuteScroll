import { crc32 } from "node:zlib";

import { describe, expect, it } from "vitest";

import { EXPORT_FORMATS, parseExportFormat, renderExport } from "../src/export/formatters.js";
import { DEFAULT_EXPORT_OPTIONS, type ExportOptions } from "../src/export/options.js";
import type { Transcription } from "../src/export/model.js";
import { unzip } from "./helpers/unzip.js";

function transcription(overrides: Partial<Transcription> = {}): Transcription {
  return {
    metadata: { platform: "public", content_type: "video", title: "Demo video", author: "Someone", duration_seconds: 9 },
    language: "en",
    method: "asr",
    transcript_text: "unused for docx",
    segments: [
      { start: 0, end: 2, speaker: null, text: "Hello there" },
      { start: 2, end: 9, speaker: null, text: "Second line" },
    ],
    uncertain_spans: [],
    on_screen_references: [],
    credits_charged: 1,
    partial: null,
    ...overrides,
  };
}

describe("docx export", () => {
  it("accepts docx and serves the WordprocessingML content type", () => {
    expect(EXPORT_FORMATS).toContain("docx");
    expect(parseExportFormat("docx")).toBe("docx");
    expect(parseExportFormat("DOCX")).toBeNull();
    const rendered = renderExport("docx", transcription());
    expect(rendered.contentType).toBe("application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    expect(rendered.encoding).toBe("latin1");
    expect(renderExport("txt", transcription()).encoding).toBeUndefined();
  });

  it("is a zip of the three Office Open XML parts", () => {
    const files = unzip(renderExport("docx", transcription()).body);
    expect([...files.keys()]).toEqual(["[Content_Types].xml", "_rels/.rels", "word/document.xml"]);
    const types = files.get("[Content_Types].xml")?.toString("utf8") ?? "";
    expect(types).toContain('PartName="/word/document.xml"');
    expect(types).toContain("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml");
    expect(files.get("_rels/.rels")?.toString("utf8")).toContain('Target="word/document.xml"');
    expect(crc32(Buffer.from("123456789")) >>> 0).toBe(0xcbf43926);
  });

  it("writes the title, then each segment as a paragraph with a monospace timestamp", () => {
    const xml = unzip(renderExport("docx", transcription()).body).get("word/document.xml")?.toString("utf8") ?? "";
    expect(xml).toContain("<w:b/>");
    expect(xml).toContain("Demo video");
    expect(xml).toContain('w:ascii="Courier New"');
    expect(xml.indexOf("Demo video")).toBeLessThan(xml.indexOf("[00:00]"));
    expect(xml).toContain("[00:00]");
    expect(xml).toContain(" Hello there");
    expect(xml).toContain("[00:02]");
    expect(xml).toContain(" Second line");
    expect(xml.match(/<w:p>/g)).toHaveLength(3);
  });

  it("omits the title paragraph when the title is missing", () => {
    const xml = unzip(renderExport("docx", transcription({
      metadata: { platform: "public", content_type: null, title: "   ", author: null, duration_seconds: 9 },
    })).body).get("word/document.xml")?.toString("utf8") ?? "";
    expect(xml).not.toContain("<w:b/>");
    expect(xml).not.toContain("Transcript");
    expect(xml.match(/<w:p>/g)).toHaveLength(2);
  });

  it("escapes XML and keeps every word and number in the segment text", () => {
    const text = "Call 1-800-555-0199 about item #42 (3.5x) and $10.00 — Tom & Jerry <3, don't drop words";
    const xml = unzip(renderExport("docx", transcription({
      segments: [{ start: 0, end: 4, speaker: "Room 101", text }],
    })).body).get("word/document.xml")?.toString("utf8") ?? "";
    expect(xml).toContain(" Room 101: Call 1-800-555-0199 about item #42 (3.5x) and $10.00 — Tom &amp; Jerry &lt;3, don't drop words");
    expect(xml).not.toContain("Tom & Jerry");
    expect(xml.match(/<w:p>/g)).toHaveLength(2);
  });

  it("uses an hour clock once the transcript is an hour or longer", () => {
    const xml = unzip(renderExport("docx", transcription({
      metadata: { platform: "public", content_type: "video", title: null, author: null, duration_seconds: 3661 },
      segments: [{ start: 61, end: 62, speaker: null, text: "still 42 words here" }],
    })).body).get("word/document.xml")?.toString("utf8") ?? "";
    expect(xml).toContain("[00:01:01]");
    expect(xml).toContain("still 42 words here");
  });

  describe("with export options", () => {
    const MONO = '<w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/></w:rPr>';

    function bodyOf(options: Partial<ExportOptions>, overrides: Partial<Transcription> = {}): string[] {
      const files = unzip(renderExport("docx", transcription(overrides), { ...DEFAULT_EXPORT_OPTIONS, ...options }).body);
      expect([...files.keys()]).toEqual(["[Content_Types].xml", "_rels/.rels", "word/document.xml"]);
      const xml = files.get("word/document.xml")?.toString("utf8") ?? "";
      expectWellFormed(xml);
      return xml.match(/<w:p>.*?<\/w:p>/gs) ?? [];
    }

    it("leaves out the monospace time run when timestamps are off", () => {
      const paragraphs = bodyOf({ timestamps: false });
      expect(paragraphs).toHaveLength(3);
      expect(paragraphs.join("")).not.toContain("Courier New");
      expect(paragraphs[1]).toBe('<w:p><w:r><w:t xml:space="preserve">Hello there</w:t></w:r></w:p>');
    });

    it("writes the title in bold and the facts as a paragraph when details are on", () => {
      const paragraphs = bodyOf({ details: "on" }, { metadata: { platform: "public", content_type: "video", title: "A <b> & c", author: "R&D\nteam", duration_seconds: 9 } });
      expect(paragraphs).toHaveLength(4);
      expect(paragraphs[0]).toBe('<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">A &lt;b&gt; &amp; c</w:t></w:r></w:p>');
      expect(paragraphs[1]).toBe('<w:p><w:r><w:t xml:space="preserve">public video · by R&amp;D team · language en · method asr · duration 00:00:09</w:t></w:r></w:p>');
    });

    it("leaves out the title too when details are off", () => {
      const paragraphs = bodyOf({ details: "off" });
      expect(paragraphs).toHaveLength(2);
      expect(paragraphs.join("")).not.toContain("Demo video");
    });

    it("joins lines into paragraphs that carry the first line's time", () => {
      expect(bodyOf({ layout: "paragraphs", details: "off" })).toEqual([
        `<w:p><w:r>${MONO}<w:t xml:space="preserve">[00:00]</w:t></w:r><w:r><w:t xml:space="preserve"> Hello there Second line</w:t></w:r></w:p>`,
      ]);
    });

    it("leaves out speaker labels when they are off", () => {
      const spoken = { segments: [{ start: 0, end: 4, speaker: "Speaker 1", text: "Hi" }] };
      expect(bodyOf({ details: "off" }, spoken)[0]).toContain(" Speaker 1: Hi<");
      expect(bodyOf({ details: "off", speakers: false }, spoken)[0]).toContain('<w:t xml:space="preserve"> Hi<');
    });

    it("is still a valid package when nothing is left to print", () => {
      expect(bodyOf({ details: "off", timestamps: false }, { segments: [] })).toEqual([]);
    });
  });
});

/** Every tag is closed in order and no bare ampersand is left. Enough to catch a broken document.xml. */
function expectWellFormed(xml: string): void {
  expect(xml.startsWith('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:document ')).toBe(true);
  expect(xml).not.toMatch(/&(?!(?:amp|lt|gt);)/);
  const open: string[] = [];
  for (const [, closing, name, selfClosing] of xml.matchAll(/<(\/?)(w:[A-Za-z]+)[^<>]*?(\/?)>/g)) {
    if (closing === "/") expect(open.pop()).toBe(name);
    else if (selfClosing !== "/") open.push(name ?? "");
  }
  expect(open).toEqual([]);
}
