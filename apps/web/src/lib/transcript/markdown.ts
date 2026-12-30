import { formatDuration, formatTimestamp, languageName } from "../format";
import type { Transcription } from "../api/types";

import type { ExportLayout } from "./export-settings";
import { paragraphsOf } from "./paragraphs";
import {
  coverageLabel,
  durationSeconds,
  methodLabel,
  platformLabel,
  recordingSeconds,
  speakerLabel,
  speakerNumbers,
} from "./view-model";

/** Settings for copied text. Anything left out keeps the text as it was before the settings existed. */
export interface TextOptions {
  readonly sourceUrl?: string | null;
  readonly timestamps?: boolean;
  readonly layout?: ExportLayout;
  /** Title and facts. On by default in Markdown, off in plain text. */
  readonly details?: boolean;
  readonly speakers?: boolean;
}

/** A time label at the very start of a line: `[MM:SS]` or `[HH:MM:SS]`. */
const LEADING_LABEL = /^\[\d{2,}:\d{2}(?::\d{2})?\][ \t]*/;

/**
 * Markdown close to the API's `md` export (docs/rest-api.md): a title heading, a metadata line,
 * then the transcript. Text is copied verbatim; only the labels are added.
 */
export function buildMarkdown(transcription: Transcription, options: TextOptions = {}): string {
  const head = options.details === false ? [] : [`# ${titleOf(transcription)}`, "", factsLine(transcription, options.sourceUrl), ""];
  const body = transcription.segments.length > 0 ? segmentText(transcription, options) : unsegmentedText(transcription, options);
  // A time at the start of a line keeps its first characters from being read as Markdown.
  return [...head, options.timestamps === false ? escapeBlockMarkers(body) : body, ""].join("\n");
}

/** Plain text. With the default settings, the transcript text exactly as the API returns it. */
export function buildPlainText(transcription: Transcription, options: TextOptions = {}): string {
  const body = plainBody(transcription, options);
  if (options.details !== true) return body;
  return [titleOf(transcription), factsLine(transcription, options.sourceUrl), "", body].join("\n");
}

function plainBody(transcription: Transcription, options: TextOptions): string {
  const { timestamps = true, layout = "lines", speakers = true } = options;
  if (transcription.segments.length === 0) return timestamps ? transcription.transcript_text : unsegmentedText(transcription, options);
  if (!timestamps || layout !== "lines" || !speakers) return segmentText(transcription, options);
  // The API's own text already carries the times and the speaker labels.
  if (transcription.transcript_text.trim() !== "") return transcription.transcript_text;
  return segmentText(transcription, { ...options, speakers: false });
}

function titleOf(transcription: Transcription): string {
  return transcription.metadata.title?.trim() || "Transcript";
}

function factsLine(transcription: Transcription, sourceUrl: string | null | undefined): string {
  const { metadata } = transcription;
  const partial = transcription.partial ?? null;
  const total = recordingSeconds(transcription);
  const facts: string[] = [`Platform: ${platformLabel(metadata.platform, metadata.content_type)}`];
  if (metadata.author) facts.push(`Author: ${metadata.author}`);
  if (partial === null || total !== null) facts.push(`Duration: ${formatDuration(total ?? 0)}`);
  if (partial !== null) facts.push(`Transcribed: ${coverageLabel(partial, total)}`);
  const language = languageName(transcription.language);
  if (language !== null) facts.push(`Language: ${language}`);
  facts.push(`Method: ${methodLabel(transcription.method)}`);
  if (sourceUrl) facts.push(`Source: ${sourceUrl}`);
  return facts.join(" · ");
}

interface Block {
  readonly start: number;
  readonly speaker: string | null;
  readonly text: string;
}

function segmentText(transcription: Transcription, options: TextOptions): string {
  const { timestamps = true, layout = "lines", speakers = true } = options;
  const duration = durationSeconds(transcription);
  const numbers = speakerNumbers(transcription.segments);
  const blocks: readonly Block[] =
    layout === "paragraphs"
      ? paragraphsOf(transcription.segments)
      : transcription.segments.map(({ start, speaker, text }) => ({ start, speaker, text: text.trim() }));
  return blocks
    .filter((block) => timestamps || block.text !== "")
    .map((block) => {
      const time = timestamps ? `${formatTimestamp(block.start, duration)} ` : "";
      const label = speakers ? speakerLabel(block.speaker, numbers) : null;
      return `${time}${label === null ? "" : `${label}: `}${block.text}`;
    })
    .join(layout === "paragraphs" ? "\n\n" : "\n");
}

/**
 * Escapes list, quote, heading, rule, fence and link definition markers at the start of a line, as the API's
 * export does. A Markdown reader would otherwise drop them, or renumber a line that starts with "7.". It
 * would hide all of a line such as "[Maria]: Yes.".
 */
function escapeBlockMarkers(text: string): string {
  return text
    .replace(/^(\d{1,9})(?=[.)](?:\s|$))/gm, "$1\\")
    .replace(/^(?=[<>]|(?:#{1,6}|[-+*])(?:\s|$)|(?:[-*_] ?){3,}$|`{3}|~{3}|\[[^\]\n]+\]:)/gm, "\\");
}

/** Text without segments has no speakers or pauses to go by, so only a leading time label can be left out. */
function unsegmentedText(transcription: Transcription, { timestamps = true }: TextOptions): string {
  return transcription.transcript_text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => (timestamps ? line : line.replace(LEADING_LABEL, "")))
    .join("\n");
}
