import type { WorkerTranscript } from "./transcript-schema.js";

/**
 * Stable error codes emitted by the media worker (PRD 9.3, 13). Never carries upstream text.
 * `upload_required` is the one the worker never sends: the API sets it on a job that waits for a file.
 */
export const WORKER_ERROR_CODES = [
  "blocked_bot_check",
  "private_or_login_required",
  "retrieval_failed",
  "unavailable",
  "drm_protected",
  "live_stream",
  "too_long",
  "no_audio_track",
  "no_speech",
  "blocked",
  "media_error",
  "asr_error",
  "file_not_found",
  "worker_misconfigured",
  "worker_timeout",
  "worker_unavailable",
  "worker_failed",
  "invalid_output",
  "upload_required",
] as const;

export type WorkerErrorCode = (typeof WORKER_ERROR_CODES)[number];

export type WorkerTarget =
  | { readonly kind: "url"; readonly url: string }
  | { readonly kind: "file"; readonly path: string };

export interface WorkerRequest {
  readonly target: WorkerTarget;
  /** ISO 639-1 code or "auto". */
  readonly language: string;
  /** Transcribe at most this much from the start. A longer recording gives a partial transcript. */
  readonly maxSeconds: number;
  /** A partial transcript of the same recording. The worker goes on from it when it can, and returns all of it. */
  readonly previous?: WorkerTranscript;
}

/** Runs one transcription. Implementations must throw `MediaWorkerError` for every failure. */
export interface MediaWorker {
  transcribe(request: WorkerRequest): Promise<WorkerTranscript>;
}
