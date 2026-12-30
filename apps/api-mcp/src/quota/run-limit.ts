import { SECONDS_PER_CREDIT } from "@mutescroll/shared";

import { lastEnd } from "../export/content.js";
import type { PartialLimit } from "../export/model.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";

/** Containers round their length, so a recording up to this much over a limit still counts as inside it. */
export const LENGTH_TOLERANCE_SECONDS = 1;

/** How far from the start one run may transcribe, and which of the two limits that is. */
export interface RunLimit {
  readonly maxSeconds: number;
  readonly limitedBy: PartialLimit;
}

/** The shorter of the length limit and what `credits` cover. `credits: null` means credits set no limit. */
export function runLimit(lengthSeconds: number, credits: number | null): RunLimit {
  const covered = credits === null ? Number.POSITIVE_INFINITY : credits * SECONDS_PER_CREDIT;
  return covered < lengthSeconds ? { maxSeconds: covered, limitedBy: "credits" } : { maxSeconds: lengthSeconds, limitedBy: "length" };
}

/**
 * Seconds a finished transcript is billed for: the part that was transcribed, or the whole recording. When
 * nothing says how long that is, its last line does.
 * The second of tolerance over the run's limit is not billed, so a run never costs more than its limit.
 */
export function billableSeconds(transcript: WorkerTranscript, maxSeconds: number): number {
  const partial = transcript.transcribed_seconds;
  if (typeof partial === "number") return Math.max(0, Math.min(partial, maxSeconds));
  const whole = Math.max(0, transcript.source.duration_seconds ?? Math.min(lastEnd(transcript.segments), maxSeconds));
  return whole > maxSeconds && whole <= maxSeconds + LENGTH_TOLERANCE_SECONDS ? maxSeconds : whole;
}
