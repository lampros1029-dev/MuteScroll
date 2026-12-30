import { lastEnd } from "../export/content.js";
import type { PartialCoverage } from "../export/model.js";
import { LENGTH_TOLERANCE_SECONDS } from "../quota/run-limit.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";

/** Two runs over the same audio can break the last lines differently. A line is at most this long. */
const LAST_LINE_SLACK_SECONDS = 30;

/** What a partial transcript covers. Null for a complete one, and for one stored before partials existed. */
export function partialOf(result: WorkerTranscript): PartialCoverage | null {
  const transcribed = result.transcribed_seconds;
  if (typeof transcribed !== "number") return null;
  const total = result.source.duration_seconds ?? null;
  return {
    transcribed_seconds: transcribed,
    total_seconds: total !== null && total > transcribed ? total : null,
    limited_by: result.limited_by ?? "length",
  };
}

/** Whether a new run that may go to `limitSeconds` would get more of the recording than this partial has. */
export function reachesFurther(result: WorkerTranscript, limitSeconds: number): boolean {
  const transcribed = result.transcribed_seconds;
  if (typeof transcribed !== "number") return false;
  // The run that made it stopped before its own limit, so the audio ended there and nothing more can come.
  if (typeof result.limit_seconds === "number" && transcribed + LENGTH_TOLERANCE_SECONDS < result.limit_seconds) return false;
  const total = result.source.duration_seconds ?? Number.POSITIVE_INFINITY;
  return Math.min(limitSeconds, total) > transcribed + LENGTH_TOLERANCE_SECONDS;
}

/**
 * How far from the start a transcript goes. The length a link declares can be shorter than the recording, so a
 * complete one goes at least to its last line. One of unknown length counts as the whole recording.
 */
export function secondsReached(result: WorkerTranscript): number {
  if (typeof result.transcribed_seconds === "number") return result.transcribed_seconds;
  return Math.max(result.source.duration_seconds ?? Number.POSITIVE_INFINITY, lastEnd(result.segments));
}

/**
 * Whether a continued run's transcript takes the place of the partial it started from. Another partial has to
 * go at least as far. A complete one only has to speak up to about the partial's last line, because after that
 * there may be silence to the end. One that stops sooner is another file, such as a preview, whatever length
 * the link declares.
 */
export function replacesPartial(result: WorkerTranscript, partial: WorkerTranscript): boolean {
  const lastLine = partial.segments.at(-1);
  if (typeof result.transcribed_seconds === "number" || lastLine === undefined || result.segments.length === 0) {
    return secondsReached(result) >= secondsReached(partial);
  }
  return lastEnd(result.segments) >= lastLine.start - LAST_LINE_SLACK_SECONDS;
}
