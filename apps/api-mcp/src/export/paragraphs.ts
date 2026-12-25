import { collapseWhitespace } from "./cues.js";
import type { TranscriptionSegment } from "./model.js";
import { secondsToMs } from "./timestamps.js";

/** A silence this long starts a new paragraph. */
export const PARAGRAPH_GAP_MS = 2_000;
/** From this length a paragraph ends at the next sentence end. */
export const PARAGRAPH_CHARS = 500;
/** From this length it ends in any case. */
export const MAX_PARAGRAPH_CHARS = 1_200;

/** Latin and Greek sentence ends (U+037E is the Greek question mark), with closing quotes or brackets after them. */
const SENTENCE_END = /[.!?…;\u037e\u00b7\u0387]["'”’»)\]]*$/;

/** Part of a transcript that is printed as one line or one paragraph. */
export type TextBlock = Pick<TranscriptionSegment, "start" | "speaker" | "text">;

/**
 * Joins consecutive segments with one space. Only whitespace changes, never a word or a number. The website
 * uses the same rule for copied text (apps/web/src/lib/transcript/paragraphs.ts).
 */
export function paragraphsOf(segments: readonly TranscriptionSegment[]): TextBlock[] {
  const paragraphs: TextBlock[] = [];
  let previousEnd = 0;
  for (const segment of segments) {
    const text = collapseWhitespace(segment.text);
    if (text === "") continue;
    const current = paragraphs.at(-1);
    if (current === undefined || startsParagraph(current, previousEnd, segment)) {
      paragraphs.push({ start: segment.start, speaker: segment.speaker, text });
    } else {
      paragraphs[paragraphs.length - 1] = { ...current, text: `${current.text} ${text}` };
    }
    previousEnd = segment.end;
  }
  return paragraphs;
}

function startsParagraph(current: TextBlock, previousEnd: number, next: TranscriptionSegment): boolean {
  if (next.speaker !== current.speaker) return true;
  // Whole milliseconds: 3.1 - 1.1 is a hair under 2 in floating point.
  if (secondsToMs(next.start) - secondsToMs(previousEnd) >= PARAGRAPH_GAP_MS) return true;
  if (current.text.length >= MAX_PARAGRAPH_CHARS) return true;
  return current.text.length >= PARAGRAPH_CHARS && SENTENCE_END.test(current.text);
}
