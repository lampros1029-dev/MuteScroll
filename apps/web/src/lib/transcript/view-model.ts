import type { PartialCoverage, Transcription, TranscriptSegment, UncertainSpan } from "../api/types";
import { formatDuration } from "../format";

export function durationSeconds(transcription: Transcription): number {
  const declared = transcription.metadata.duration_seconds;
  if (declared !== null && declared > 0) return declared;
  const lastSegment = transcription.segments.at(-1);
  return lastSegment === undefined ? 0 : lastSegment.end;
}

/**
 * Length of the recording itself, to state as a fact. Null when it is not known: the end of a partial
 * transcript is not the end of the recording.
 */
export function recordingSeconds(transcription: Transcription): number | null {
  const partial = transcription.partial ?? null;
  const declared = transcription.metadata.duration_seconds;
  if (partial !== null) return partial.total_seconds ?? (declared !== null && declared > partial.transcribed_seconds ? declared : null);
  const seconds = durationSeconds(transcription);
  return seconds > 0 ? seconds : null;
}

/** "first 10:00 of 2:14:03", or "first 10:00" when the full length is not known. */
export function coverageLabel(partial: PartialCoverage, total: number | null): string {
  const covered = `first ${formatDuration(partial.transcribed_seconds)}`;
  return total === null ? covered : `${covered} of ${formatDuration(total)}`;
}

/**
 * Speakers are shown only as "Speaker N", numbered by first appearance (PRD 11.1).
 * Raw diarization labels such as SPEAKER_00 are never displayed.
 */
export function speakerNumbers(segments: readonly TranscriptSegment[]): ReadonlyMap<string, number> {
  const numbers = new Map<string, number>();
  for (const segment of segments) {
    const speaker = segment.speaker;
    if (speaker !== null && !numbers.has(speaker)) numbers.set(speaker, numbers.size + 1);
  }
  return numbers;
}

export function speakerLabel(speaker: string | null, numbers: ReadonlyMap<string, number>): string | null {
  if (speaker === null) return null;
  const number = numbers.get(speaker);
  return number === undefined ? null : `Speaker ${number}`;
}

/** Label for a person reading a transcript. Host ids stay internal and are not shown. */
export function platformLabel(platform: string, contentType: string | null = null): string {
  if (platform === "upload") return "Uploaded file";
  if (platform === "unknown") return "Unknown source";
  if (contentType === "audio") return "Public link";
  return "Public video";
}

export function contentTypeLabel(contentType: string | null): string | null {
  if (contentType === null || contentType === "") return null;
  if (contentType === "audio") return "Audio";
  if (contentType === "file") return "File";
  return "Video";
}

/** Heading for a transcript the source gave no title for. An upload can be audio, so it is not called a video. */
export function untitledLabel(metadata: { readonly platform: string; readonly content_type: string | null }): string {
  if (metadata.content_type === "audio") return "Untitled audio";
  if (metadata.platform === "upload" && metadata.content_type !== "video") return "Untitled file";
  return "Untitled video";
}

export function methodLabel(method: string): string {
  switch (method) {
    case "captions":
      return "Platform captions";
    case "captions_auto":
      return "Auto-generated captions";
    case "captions_vendor":
      return "Vendor captions";
    case "asr":
      return "Speech recognition";
    default:
      return "Transcribed from audio";
  }
}

/** Explains a worker flag in plain language. Unknown reasons get the generic wording. */
export function reasonExplanation(reason: string): string {
  switch (reason) {
    case "low_confidence":
      return "The speech model was unsure of these words. Check them against the audio before you quote them.";
    case "low_confidence_segment":
      return "The speech model was unsure of this whole sentence. Check it against the audio before you quote it.";
    default:
      return "The speech model flagged this as uncertain. Check it against the audio before you quote it.";
  }
}

export function reasonLabel(reason: string): string {
  switch (reason) {
    case "low_confidence":
      return "Low confidence";
    case "low_confidence_segment":
      return "Unsure about this sentence";
    default:
      return "Flagged";
  }
}

/** Index of the segment that covers `seconds`, or the closest one by start time. */
export function nearestSegmentIndex(segments: readonly TranscriptSegment[], seconds: number): number {
  let best = -1;
  let bestDistance = Number.POSITIVE_INFINITY;
  segments.forEach((segment, index) => {
    if (seconds >= segment.start && seconds < segment.end) {
      best = index;
      bestDistance = 0;
      return;
    }
    const distance = Math.abs(segment.start - seconds);
    if (bestDistance > 0 && distance < bestDistance) {
      best = index;
      bestDistance = distance;
    }
  });
  return best;
}

/** Uncertain spans sorted by time, for the review list. */
export function sortedSpans(spans: readonly UncertainSpan[]): UncertainSpan[] {
  return [...spans].sort((a, b) => a.start - b.start || a.end - b.end);
}
