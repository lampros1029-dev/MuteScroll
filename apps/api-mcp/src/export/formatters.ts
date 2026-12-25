import { blocksOf, factsOf, lastEnd, stampOf, titleOf, withoutStamps } from "./content.js";
import { buildCues, collapseWhitespace, type Cue } from "./cues.js";
import { renderDocx } from "./docx.js";
import type { Transcription } from "./model.js";
import { DEFAULT_EXPORT_OPTIONS, type ExportOptions } from "./options.js";
import { srtTimestamp, vttTimestamp } from "./timestamps.js";

export const EXPORT_FORMATS = ["txt", "md", "srt", "vtt", "json", "docx"] as const;
export type ExportFormat = (typeof EXPORT_FORMATS)[number];

export interface RenderedExport {
  readonly body: string;
  readonly contentType: string;
  /**
   * Set when `body` is raw file bytes, one character per byte (`Buffer.from(body, encoding)`).
   * Text formats omit this and are UTF-8 strings.
   */
  readonly encoding?: "latin1";
}

/** Returns the format, or null when it is not one we export. Missing means plain text. */
export function parseExportFormat(raw: string | undefined): ExportFormat | null {
  if (raw === undefined) return "txt";
  return (EXPORT_FORMATS as readonly string[]).includes(raw) ? (raw as ExportFormat) : null;
}

/**
 * Pure rendering of a transcript into a downloadable file body (docs/rest-api.md). An option that does not
 * apply to the format is ignored: subtitles always carry times, and JSON is always the whole object.
 */
export function renderExport(
  format: ExportFormat,
  transcription: Transcription,
  options: ExportOptions = DEFAULT_EXPORT_OPTIONS,
): RenderedExport {
  switch (format) {
    case "txt":
      return { body: plainTextOf(transcription, options), contentType: "text/plain; charset=utf-8" };
    case "md":
      return { body: markdownOf(transcription, options), contentType: "text/markdown; charset=utf-8" };
    case "srt":
      return { body: formatSrt(cuesOf(transcription, options)), contentType: "application/x-subrip; charset=utf-8" };
    case "vtt":
      return { body: formatVtt(cuesOf(transcription, options)), contentType: "text/vtt; charset=utf-8" };
    case "json":
      return { body: `${JSON.stringify(transcription, null, 2)}\n`, contentType: "application/json; charset=utf-8" };
    case "docx": {
      const docx = renderDocx(transcription, options);
      return { body: docx.body, contentType: docx.contentType, encoding: "latin1" };
    }
    default: {
      const unreachable: never = format;
      throw new Error(`Unhandled export format: ${String(unreachable)}`);
    }
  }
}

/** SubRip: numbered cues, comma milliseconds, blank line between cues. */
export function formatSrt(cues: readonly Cue[]): string {
  return cues
    .map((cue, index) => `${index + 1}\n${srtTimestamp(cue.startMs)} --> ${srtTimestamp(cue.endMs)}\n${cue.text}\n`)
    .join("\n");
}

/** WebVTT: header, then dot-millisecond cues. Cue text is escaped so markup cannot break the file. */
export function formatVtt(cues: readonly Cue[]): string {
  const blocks = cues.map(
    (cue) => `${vttTimestamp(cue.startMs)} --> ${vttTimestamp(cue.endMs)}\n${escapeVtt(cue.text)}\n`,
  );
  return `WEBVTT\n\n${blocks.join("\n")}`;
}

export function escapeVtt(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function cuesOf(transcription: Transcription, options: ExportOptions): Cue[] {
  const { segments } = transcription;
  return buildCues(options.speakers ? segments : segments.map((segment) => ({ ...segment, speaker: null })));
}

/** The transcript text as the worker wrote it, or laid out again from the segments when an option changes it. */
function plainTextOf(transcription: Transcription, options: ExportOptions): string {
  const body = withTrailingNewline(plainBodyOf(transcription, options));
  if (options.details !== "on") return body;
  return `${titleOf(transcription)}\n${collapseWhitespace(factsOf(transcription))}\n\n${body}`;
}

function plainBodyOf(transcription: Transcription, options: ExportOptions): string {
  const asWritten = options.timestamps && options.layout === "lines" && options.speakers;
  if (asWritten || transcription.segments.length === 0) return unsegmentedText(transcription, options);
  const spoken = transcription.segments.filter((segment) => segment.text.trim() !== "");
  return linesOf({ ...transcription, segments: spoken }, options).join(options.layout === "paragraphs" ? "\n\n" : "\n");
}

/** Title heading and a metadata line unless details are off, then one paragraph per segment or joined paragraph. */
function markdownOf(transcription: Transcription, options: ExportOptions): string {
  const body =
    transcription.segments.length > 0
      ? linesOf(transcription, options).join("\n\n")
      : unsegmentedText(transcription, options).trim();
  // A time at the start of a line keeps its first characters from being read as Markdown.
  const safeBody = options.timestamps ? body : escapeBlockMarkers(body);
  if (options.details === "off") return `${safeBody}\n`;
  return `# ${escapeMarkdown(titleOf(transcription))}\n\n${escapeMarkdown(factsOf(transcription))}\n\n${safeBody}\n`;
}

function linesOf(transcription: Transcription, options: ExportOptions): string[] {
  const total = transcription.metadata.duration_seconds ?? lastEnd(transcription.segments);
  return blocksOf(transcription.segments, options).map((block) => {
    const time = options.timestamps ? `${stampOf(block.start, total)} ` : "";
    const speaker = block.speaker ? `${block.speaker}: ` : "";
    return `${time}${speaker}${collapseWhitespace(block.text)}`;
  });
}

/** Without segments there is nothing to lay out: only the times at the start of the lines can be left out. */
function unsegmentedText({ transcript_text: text }: Transcription, { timestamps }: ExportOptions): string {
  return timestamps ? text : withoutStamps(text);
}

/**
 * Escapes list, quote, heading, rule and fence markers at the start of a line. A Markdown reader would
 * otherwise drop them, or renumber a line that starts with "7." when it follows one with "5.". It would hide
 * a whole line that starts like "[Maria]:" or "[^1]:", which it reads as a link or footnote definition, and
 * everything after a line that starts like "<!--", which it reads as HTML.
 */
function escapeBlockMarkers(text: string): string {
  return text
    .replace(/^(\d{1,9})(?=[.)](?:\s|$))/gm, "$1\\")
    .replace(/^(?=[<>]|(?:#{1,6}|[-+*])(?:\s|$)|(?:[-*_] ?){3,}$|`{3}|~{3}|\[(?:\\.|[^\]\\\n])+\]:)/gm, "\\");
}

function escapeMarkdown(text: string): string {
  return text.replace(/[\\`*_[\]<>]/g, "\\$&");
}

function withTrailingNewline(text: string): string {
  return text.endsWith("\n") ? text : `${text}\n`;
}
