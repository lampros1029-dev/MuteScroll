import type { UrlErrorCode } from "@mutescroll/shared";

import type { PartialCoverage, PartialLimit } from "../export/model.js";
import { ACCEPTED_FORMATS } from "../upload/media-types.js";
import type { WorkerErrorCode } from "../worker/types.js";

/** Every code a tool can return in `error.code`. Upstream text is never part of this set. */
export type ToolErrorCode =
  | UrlErrorCode
  | "invalid_language"
  | "rate_limited"
  | "quota_exceeded"
  | "not_found"
  | WorkerErrorCode;

export interface CopyOptions {
  readonly plansUrl: string;
  readonly retryAfterSeconds?: number;
  readonly resetsAt?: Date;
  /** The length limit that applied to the caller, for `too_long`. */
  readonly limitSeconds?: number;
}

export interface FailureCopy {
  readonly message: string;
  /** True when an upload link is useful. Only retrieval failures and a missing file qualify (PRD 14). */
  readonly offerUpload: boolean;
}

const UPLOAD_HELPS: ReadonlySet<ToolErrorCode> = new Set<ToolErrorCode>([
  "blocked_bot_check",
  "private_or_login_required",
  "retrieval_failed",
  "unavailable",
  "drm_protected",
  "live_stream",
  "too_long",
  "upload_required",
]);

export function offersUpload(code: ToolErrorCode): boolean {
  return UPLOAD_HELPS.has(code);
}

const INTERNAL_RETRY = "Reason: an internal fault on MuteScroll's side, not a problem with the link or the file. Please try again in a few minutes. You weren't charged for this.";

/** PRD 13 wording (model-facing, rephrased naturally by the host), plus copy for codes PRD 13 does not cover. */
export function copyFor(code: ToolErrorCode, options: CopyOptions): FailureCopy {
  const message = messageFor(code, options);
  return { message, offerUpload: offersUpload(code) };
}

function messageFor(code: ToolErrorCode, options: CopyOptions): string {
  switch (code) {
    case "invalid_url":
      return "That doesn't look like a valid link. Paste the full https:// link, or upload the audio or video file.";
    case "unsupported_url":
      return "MuteScroll reads a public video link when it can reach it. Other links get the one-time upload path.";
    case "unsafe_url":
      return "This link can't be processed. Only public http(s) video links are accepted.";
    case "invalid_language":
      return "Language must be 'auto' or a two-letter ISO 639-1 code such as 'en' or 'el'.";
    case "rate_limited":
      return `Too many requests in a short time. Try again in ${options.retryAfterSeconds ?? 60} seconds.`;
    case "quota_exceeded":
      return `You've used this period's transcriptions. They reset on ${formatReset(options.resetsAt)}. Plan details: ${options.plansUrl}`;
    case "not_found":
      return "No transcription was found for that job_id. It may have expired; start the transcription again.";
    case "blocked_bot_check":
      return "Reason: the site behind this link stopped MuteScroll's server with an automated-access check, so the link could not be read. This is a block on this link, not a problem with the account or its credits, and nothing was charged. MuteScroll does not sign in or bypass that check. Use the one-time upload path: upload the video or audio file and it is transcribed the same way.";
    case "retrieval_failed":
      return "Reason: MuteScroll could not fetch a video or recording from this link. The hosting site returned no readable video or audio: the link may not open a single video or recording, the site may not be one MuteScroll can read, or the fetch failed. Nothing was charged. Check that the link opens the video or recording itself, or use the one-time upload path.";
    case "private_or_login_required":
      return "Reason: the site behind this link asked for a sign-in or special access before serving it. That happens with private, members-only, and age-restricted media, and with some media that plays in a browser but is closed to automated readers. MuteScroll does not sign in or bypass access controls. Nothing was charged. Use the one-time upload path.";
    case "unavailable":
      return "Reason: the hosting site reports the media at this link as unavailable or removed, or the link is wrong. Nothing was charged. Check the link. If you have a copy you can access, upload the file and I'll transcribe it.";
    case "drm_protected":
      return "Reason: this media is copy-protected (DRM), so MuteScroll cannot read it. Nothing was charged. If you have a copy you are allowed to use, use the one-time upload path.";
    case "live_stream":
      return "Reason: this link is a live stream, and live streams can't be transcribed yet. Nothing was charged. Try again after the stream ends, or upload a recording.";
    case "too_long":
      return `Reason: this video or audio is longer than the ${limitPhrase(options.limitSeconds)} for one transcription on this account. Nothing was charged. Plan details: ${options.plansUrl}. You can also upload a shorter file.`;
    case "no_audio_track":
      return "Reason: the media was read, but it has no audio track, so there is nothing to transcribe. Nothing was charged.";
    case "no_speech":
      return "Reason: the media was read, but no meaningful speech was found in it (music or sound only). Nothing was charged.";
    case "blocked":
      return "Reason: this link can't be processed. Only public http(s) video links are accepted.";
    case "media_error":
      return "Reason: this media could not be decoded. The file may be damaged or in an unsupported format. You weren't charged for this.";
    case "asr_error":
      return "Reason: the media was read, but the speech-recognition step failed. This is a temporary fault on MuteScroll's side, not a problem with the link or the file. You weren't charged for this. Try again in a few minutes.";
    case "worker_timeout":
      return "Reason: the transcription ran out of time before it finished, which can happen with long or slow-to-fetch media. You weren't charged for this. Try again in a few minutes, or upload a shorter file.";
    case "upload_required":
      return `Reason: MuteScroll was given a file, not a public link, and it cannot open a file that is attached to a chat or stored on a device. Nothing is wrong with the file, and nothing was charged. Use the one-time upload path: open the upload link and choose the audio or video file there. ${ACCEPTED_FORMATS}`;
    case "worker_unavailable":
    case "worker_misconfigured":
    case "worker_failed":
    case "invalid_output":
    case "file_not_found":
      return INTERNAL_RETRY;
    default: {
      const unreachable: never = code;
      throw new Error(`Unhandled tool error code: ${String(unreachable)}`);
    }
  }
}

/**
 * The line a partial transcript ends with in a tool's text result, so the assistant does not present it as the
 * whole recording. Structured content never carries it.
 */
export function partialNote(partial: PartialCoverage, plansUrl: string): string {
  const total = partial.total_seconds === null ? "the recording" : clock(partial.total_seconds);
  return `Note: this transcript is partial. It covers the first ${clock(partial.transcribed_seconds)} of ${total}, not the whole recording. ${partialReason(partial.limited_by)} Tell the person so. Plan details: ${plansUrl}`;
}

function partialReason(limitedBy: PartialLimit): string {
  switch (limitedBy) {
    case "length":
      return "That is the length limit for one transcription here.";
    case "credits":
      return "That is as far as the credits left for transcription go.";
    default: {
      const unreachable: never = limitedBy;
      throw new Error(`Unhandled partial limit: ${String(unreachable)}`);
    }
  }
}

/** "10:00", "2:14:03". */
function clock(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(whole / 3600);
  const minutes = Math.floor((whole % 3600) / 60);
  const pad = (value: number): string => String(value).padStart(2, "0");
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(whole % 60)}` : `${minutes}:${pad(whole % 60)}`;
}

function limitPhrase(limitSeconds: number | undefined): string {
  const limit = limitSeconds === undefined ? null : formatLimit(limitSeconds);
  return limit === null ? "limit" : `${limit} limit`;
}

/** "10-minute", "3-hour", "1-hour 30-minute": whole minutes, rounded down. Null when there is nothing sensible to say. */
export function formatLimit(limitSeconds: number): string | null {
  if (!Number.isFinite(limitSeconds) || limitSeconds < 60) return null;
  const minutes = Math.floor(limitSeconds / 60);
  if (minutes < 60) return `${minutes}-minute`;
  const rest = minutes % 60;
  const hours = `${Math.floor(minutes / 60)}-hour`;
  return rest === 0 ? hours : `${hours} ${rest}-minute`;
}

function formatReset(resetsAt: Date | undefined): string {
  return resetsAt === undefined ? "later" : resetsAt.toUTCString();
}
