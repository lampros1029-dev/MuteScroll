import type { CallToolResult } from "@modelcontextprotocol/sdk/types.js";

import type { Job } from "../jobs/types.js";
import { copyFor, type ToolErrorCode } from "./messages.js";
import type { ToolOutput } from "./schemas.js";

export interface FailureDetails {
  readonly jobId?: string;
  readonly uploadUrl?: string;
  readonly resetsAt?: Date;
  readonly retryAfterSeconds?: number;
  /** Length limit for the caller. Only reported with `too_long`. */
  readonly limitSeconds?: number;
  readonly plansUrl: string;
}

export function processingOutput(jobId: string): ToolOutput {
  return { status: "processing", job_id: jobId };
}

/** Completed result. `quotaRemaining` is only set on transcribe calls, for the requesting client. */
export function completedOutput(job: Job, quotaRemaining?: number): ToolOutput | null {
  const result = job.result;
  if (result === null) return null;
  return {
    status: "completed",
    job_id: job.id,
    source: result.source,
    language: result.language ?? null,
    method: result.method,
    transcript_text: result.transcript_text,
    segments: result.segments,
    uncertain_spans: result.uncertain_spans,
    on_screen_references: result.on_screen_references,
    credits_charged: job.creditsCharged,
    ...(quotaRemaining === undefined ? {} : { quota: { remaining_this_period: quotaRemaining } }),
  };
}

export function failureOutput(code: ToolErrorCode, details: FailureDetails): ToolOutput {
  const limitSeconds = code === "too_long" ? details.limitSeconds : undefined;
  const copy = copyFor(code, {
    plansUrl: details.plansUrl,
    ...(details.resetsAt === undefined ? {} : { resetsAt: details.resetsAt }),
    ...(details.retryAfterSeconds === undefined ? {} : { retryAfterSeconds: details.retryAfterSeconds }),
    ...(limitSeconds === undefined ? {} : { limitSeconds }),
  });
  return {
    status: "failed",
    ...(details.jobId === undefined ? {} : { job_id: details.jobId }),
    error: {
      code,
      message: copy.message,
      ...(details.uploadUrl !== undefined && copy.offerUpload ? { upload_url: details.uploadUrl } : {}),
      ...(details.resetsAt === undefined ? {} : { resets_at: details.resetsAt.toISOString() }),
      ...(details.retryAfterSeconds === undefined ? {} : { retry_after_seconds: details.retryAfterSeconds }),
      ...(limitSeconds === undefined ? {} : { limit_seconds: limitSeconds }),
    },
  };
}

export interface WwwAuthenticate {
  readonly error: string;
  readonly error_description: string;
}

/** Text for hosts that only read `content`; `structuredContent` carries the full PRD 8.1 shape. */
/**
 * A chat reply shows roughly this much text before a host starts to shorten or summarize it. Past it,
 * the text result ends with a note asking for the full text in a canvas or a file, and a link to the
 * transcript page. Counted in words, or in characters for scripts written without spaces.
 */
export const LONG_TRANSCRIPT_WORDS = 1000;
export const LONG_TRANSCRIPT_CHARS = 6000;

export function isLongTranscript(text: string): boolean {
  if (text.length >= LONG_TRANSCRIPT_CHARS) return true;
  return text.split(/\s+/).filter((word) => word !== "").length >= LONG_TRANSCRIPT_WORDS;
}

/** The website page that shows a finished job in full, with its exports. */
export function transcriptPageUrl(webOrigin: string, jobId: string): string {
  return `${webOrigin}/try?job=${encodeURIComponent(jobId)}`;
}

/**
 * `webOrigin` adds the long-transcript note to the text result. The structured content and the tool
 * definitions are the same with or without it.
 */
export function toCallToolResult(output: ToolOutput, wwwAuthenticate?: WwwAuthenticate, webOrigin?: string): CallToolResult {
  return {
    content: [{ type: "text", text: textFor(output, webOrigin) }],
    structuredContent: output,
    isError: output.status === "failed",
    ...(wwwAuthenticate === undefined ? {} : { _meta: { "mcp/www_authenticate": wwwAuthenticate } }),
  };
}

function textFor(output: ToolOutput, webOrigin?: string): string {
  switch (output.status) {
    case "completed": {
      const text = output.transcript_text ?? "";
      if (webOrigin === undefined || !isLongTranscript(text)) return text;
      const page = output.job_id === undefined ? "" : ` The full transcript, with exports, is also here: ${transcriptPageUrl(webOrigin, output.job_id)}`;
      return `${text}

---
Note: this transcript is long. Show the person the full text exactly as written, not a summary: open it in a canvas or give it as a file when you can.${page}`;
    }
    case "processing":
      return `The transcription is still running. Call get_transcription with job_id "${output.job_id ?? ""}" in a moment.`;
    case "failed": {
      const error = output.error;
      if (error === undefined) return "The transcription failed.";
      if (error.upload_url === undefined) return error.message;
      // Hosts that only read `content` still need the id the upload completes.
      const followUp =
        output.job_id === undefined
          ? ""
          : ` After the file is uploaded, call get_transcription with job_id "${output.job_id}".`;
      return `${error.message} Upload link: ${error.upload_url}${followUp}`;
    }
    default: {
      const unreachable: never = output.status;
      throw new Error(`Unhandled status: ${String(unreachable)}`);
    }
  }
}
