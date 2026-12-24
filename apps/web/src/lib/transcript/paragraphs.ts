import type { TranscriptSegment } from "../api/types";

/** Same rule as the API's `layout=paragraphs` export (docs/rest-api.md), so copied and downloaded text agree. */
export const PARAGRAPH_GAP_SECONDS = 2;
/** From this length a paragraph ends at the next sentence end. */
export const PARAGRAPH_CHARS = 500;
/** From this length it ends in any case. */
export const MAX_PARAGRAPH_CHARS = 1200;

/** Latin and Greek sentence ends (U+037E is the Greek question mark), with a closing quote or bracket after them. */
const SENTENCE_END = /[.!?…;\u037e·\u0387]["'”’»)\]]*$/;

export interface Paragraph {
  /** Time of the first segment. */
  readonly start: number;
  readonly speaker: string | null;
  readonly text: string;
}

/** Joins consecutive segments with one space. Only whitespace changes, never a word or a number. */
export function paragraphsOf(segments: readonly TranscriptSegment[]): readonly Paragraph[] {
  const paragraphs: Paragraph[] = [];
  let previousEnd = 0;
  for (const segment of segments) {
    const text = segment.text.replace(/\s+/g, " ").trim();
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

function startsParagraph(current: Paragraph, previousEnd: number, next: TranscriptSegment): boolean {
  if (next.speaker !== current.speaker) return true;
  // Compared in milliseconds: 3.1 - 1.1 is a hair under 2 in floating point.
  if (Math.round((next.start - previousEnd) * 1000) >= PARAGRAPH_GAP_SECONDS * 1000) return true;
  if (current.text.length >= MAX_PARAGRAPH_CHARS) return true;
  return current.text.length >= PARAGRAPH_CHARS && SENTENCE_END.test(current.text);
}
