import { formatTimestamp } from "@mutescroll/shared";

import { collapseWhitespace } from "./cues.js";
import type { Transcription, TranscriptionSegment } from "./model.js";
import type { ExportOptions } from "./options.js";
import { paragraphsOf, type TextBlock } from "./paragraphs.js";
import { clockFromSeconds } from "./timestamps.js";

/** What a person reads in the txt, Markdown and DOCX exports, before each format's own escaping. */

export function titleOf(transcription: Transcription): string {
  return collapseWhitespace(transcription.metadata.title ?? "") || "Transcript";
}

/** Source, author, language, method and length, and how far a partial transcript goes. */
export function factsOf(transcription: Transcription): string {
  const { metadata, language, method, partial } = transcription;
  // The last line of a partial transcript says nothing about the length of the recording.
  const duration = metadata.duration_seconds ?? (partial === null ? lastEnd(transcription.segments) : 0);
  return [
    sourceLabel(metadata),
    metadata.author ? `by ${metadata.author}` : null,
    language ? `language ${language}` : null,
    `method ${method}`,
    duration > 0 ? `duration ${clockFromSeconds(duration)}` : null,
    partial === null ? null : coverageOf(partial),
  ]
    .filter((fact): fact is string => fact !== null)
    .join(" · ");
}

function coverageOf(partial: NonNullable<Transcription["partial"]>): string {
  const first = `first ${clockFromSeconds(partial.transcribed_seconds)}`;
  return partial.total_seconds === null ? first : `${first} of ${clockFromSeconds(partial.total_seconds)}`;
}

/** Host ids stay in the JSON object. A person reading the file sees a general source label. */
function sourceLabel({ platform, content_type: kind }: Transcription["metadata"]): string {
  const audio = kind === "audio";
  if (platform === "upload") return audio ? "uploaded audio file" : kind === "video" ? "uploaded video file" : "uploaded file";
  if (platform === "unknown") return "unknown source";
  return audio ? "public audio" : "public video";
}

/**
 * The lines or paragraphs to print, with the speaker removed when labels are off. A segment with no words
 * keeps its line only while it has a time to show.
 */
export function blocksOf(segments: readonly TranscriptionSegment[], options: ExportOptions): readonly TextBlock[] {
  const blocks: readonly TextBlock[] = layoutBlocks(segments, options);
  return options.speakers ? blocks : blocks.map((block) => ({ ...block, speaker: null }));
}

function layoutBlocks(segments: readonly TranscriptionSegment[], { layout, timestamps }: ExportOptions): readonly TextBlock[] {
  switch (layout) {
    case "lines":
      return timestamps ? segments : segments.filter((segment) => segment.text.trim() !== "");
    case "paragraphs":
      return paragraphsOf(segments);
    default: {
      const unreachable: never = layout;
      throw new Error(`Unhandled export layout: ${String(unreachable)}`);
    }
  }
}

/** `[MM:SS]`, or `[HH:MM:SS]` when the recording is an hour or longer. */
export function stampOf(startSeconds: number, totalSeconds: number): string {
  return formatTimestamp(Number.isFinite(startSeconds) ? Math.max(0, startSeconds) : 0, Math.max(0, totalSeconds));
}

/** transcript_text without the time at the start of each line. Times inside a line are words and stay. */
export function withoutStamps(transcriptText: string): string {
  return transcriptText.replace(/^\[\d{2,}:\d{2}(?::\d{2})?\][ \t]*/gm, "");
}

export function lastEnd(segments: readonly Pick<TranscriptionSegment, "end">[]): number {
  return segments.reduce((latest, segment) => Math.max(latest, Number.isFinite(segment.end) ? segment.end : 0), 0);
}
