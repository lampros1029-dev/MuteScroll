import { errorCodeForExitCode, isWorkerErrorCode, MediaWorkerError } from "./errors.js";
import { workerTranscriptSchema, type WorkerTranscript } from "./transcript-schema.js";
import type { WorkerErrorCode } from "./types.js";

/**
 * Turns the worker process outcome into a transcript or a typed error.
 * Success: exit 0 with the `to_dict()` JSON on stdout.
 * Failure: non-zero exit with `{"status":"error","error":{"code":...}}` on stdout (cli.py --json),
 * or the exit-code mapping when that object is missing.
 */
export function parseWorkerOutput(stdout: string, exitCode: number): WorkerTranscript {
  if (exitCode === 0) return parseSuccess(stdout);
  const reported = errorFromStdout(stdout);
  throw new MediaWorkerError(reported?.code ?? errorCodeForExitCode(exitCode), reported?.reason);
}

function parseSuccess(stdout: string): WorkerTranscript {
  const json = tryParseJson(stdout);
  const parsed = workerTranscriptSchema.safeParse(json);
  if (!parsed.success) throw new MediaWorkerError("invalid_output");
  return parsed.data;
}

/** A reason is accepted only as a short lowercase token, so upstream text can never ride along in it. */
const REASON_TOKEN = /^[a-z0-9_]{1,32}$/;

function errorFromStdout(stdout: string): { code: WorkerErrorCode; reason: string | undefined } | null {
  const json = tryParseJson(stdout);
  if (typeof json !== "object" || json === null || !("error" in json)) return null;
  const error = (json as { error: unknown }).error;
  if (typeof error !== "object" || error === null || !("code" in error)) return null;
  const code = (error as { code: unknown }).code;
  if (!isWorkerErrorCode(code)) return null;
  const reason = (error as { reason?: unknown }).reason;
  return { code, reason: typeof reason === "string" && REASON_TOKEN.test(reason) ? reason : undefined };
}

function tryParseJson(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}
