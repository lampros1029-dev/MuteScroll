import { PLANS_PATH } from "../site";
import { ACCEPTED_LABEL } from "../upload";

import type { Failure } from "./types";

/** Every error code the UI has copy for. Unknown codes fall back to the HTTP status. */
export const KNOWN_ERROR_CODES = [
  "invalid_url",
  "unsupported_url",
  "unsafe_url",
  "invalid_language",
  "unavailable",
  "private_or_login_required",
  "blocked_bot_check",
  "retrieval_failed",
  "drm_protected",
  "live_stream",
  "too_long",
  "no_speech",
  "no_audio_track",
  "media_error",
  "quota_exceeded",
  "rate_limited",
  "not_found",
  "asr_error",
  "internal",
  "payment_required",
  "conflict",
  "file_too_large",
  "unsupported_file",
  "upstream_error",
  "server_error",
  "bad_request",
  "network_error",
  "invalid_response",
] as const;

export type KnownErrorCode = (typeof KNOWN_ERROR_CODES)[number];

/** Codes where retrieving from the platform failed, so an upload is the way forward (PRD 13, 14). */
const UPLOAD_CODES: ReadonlySet<string> = new Set<KnownErrorCode>([
  "unavailable",
  "private_or_login_required",
  "blocked_bot_check",
  "retrieval_failed",
  "drm_protected",
  "live_stream",
  "too_long",
]);

const RETRYABLE_CODES: ReadonlySet<string> = new Set<KnownErrorCode>([
  "blocked_bot_check",
  "retrieval_failed",
  "rate_limited",
  "asr_error",
  "internal",
  "upstream_error",
  "server_error",
  "network_error",
]);

/**
 * Job failures. The API words these for an assistant ("Reason: ...", with its own next step), so the
 * site states the same reason in its own words. Every other code shows the API message.
 */
const OWN_REASON_CODES: ReadonlySet<string> = new Set<KnownErrorCode>([
  "unavailable",
  "private_or_login_required",
  "blocked_bot_check",
  "retrieval_failed",
  "drm_protected",
  "live_stream",
  "too_long",
  "no_speech",
  "no_audio_track",
  "media_error",
  "asr_error",
]);

export interface FailureView {
  readonly title: string;
  readonly message: string;
  readonly nextStep: string;
  readonly offerUpload: boolean;
  readonly retryable: boolean;
  readonly link: { readonly href: string; readonly label: string } | null;
}

interface Copy {
  readonly title: string;
  readonly fallbackMessage: string;
  readonly nextStep: string;
  readonly link?: { readonly href: string; readonly label: string };
}

const PLANS_LINK = { href: PLANS_PATH, label: "See plans and limits" } as const;

export function isKnownErrorCode(code: string): code is KnownErrorCode {
  return (KNOWN_ERROR_CODES as readonly string[]).includes(code);
}

/** Maps an HTTP status (or 0 for "no response") to a known code, for responses without one. */
export function codeFromStatus(status: number): KnownErrorCode {
  if (status === 0) return "network_error";
  if (status === 400) return "bad_request";
  if (status === 402) return "payment_required";
  if (status === 404) return "not_found";
  if (status === 409) return "conflict";
  if (status === 413) return "file_too_large";
  if (status === 415) return "unsupported_file";
  if (status === 429) return "rate_limited";
  if (status === 502) return "upstream_error";
  if (status >= 500) return "server_error";
  return "internal";
}

function copyFor(code: KnownErrorCode, limitSeconds?: number): Copy {
  switch (code) {
    case "invalid_url":
      return {
        title: "That link isn't valid",
        fallbackMessage: "That doesn't look like a valid video link.",
        nextStep: "Paste the full link, starting with https://. For an audio or video file, use the upload box.",
      };
    case "unsupported_url":
      return {
        title: "This link isn't supported",
        fallbackMessage: "This isn't a supported video link.",
        nextStep: "Paste a public video link, or upload the file: audio or video.",
      };
    case "unsafe_url":
      return {
        title: "This link can't be processed",
        fallbackMessage: "Only public http(s) video links are accepted.",
        nextStep: "Use a public video link without login details in it.",
      };
    case "invalid_language":
      return {
        title: "Language not recognised",
        fallbackMessage: "Choose a language from the list, or leave it on automatic.",
        nextStep: "Pick a language from the list, or leave it on automatic.",
      };
    case "unavailable":
      return {
        title: "This video isn't available",
        fallbackMessage: "The site that hosts this video says it is unavailable or was removed, or the link is wrong. No credits were used.",
        nextStep: "Check the link. If you have a copy you can use, upload it.",
      };
    case "private_or_login_required":
      return {
        title: "This video needs a sign-in",
        fallbackMessage:
          "The site that hosts this video asked for a sign-in or special access. That happens with private, members-only and age-restricted videos, and with some that play in a browser but are closed to automated readers. No credits were used.",
        nextStep: "MuteScroll does not sign in or bypass access controls. Upload a copy you're allowed to use.",
      };
    case "blocked_bot_check":
      return {
        title: "The video's site blocked our server",
        fallbackMessage:
          "The site that hosts this video stopped our server with an automated-access check, so the link could not be read. It is a block on this link, not a problem with your account. No credits were used.",
        nextStep: "MuteScroll does not sign in or bypass that check. Upload the video or audio file instead: it is transcribed the same way.",
      };
    case "retrieval_failed":
      return {
        title: "We couldn't fetch a video from this link",
        fallbackMessage:
          "The site returned no video or audio we could read. The link may not open a single video, the site may not be one MuteScroll can read, or the fetch failed. No credits were used.",
        nextStep: "Check that the link opens the video itself and try again, or upload the audio or video file instead.",
      };
    case "drm_protected":
      return {
        title: "This video is copy-protected",
        fallbackMessage: "This video is copy-protected (DRM), so MuteScroll can't read it. No credits were used.",
        nextStep: "If you have a copy you're allowed to use, upload it.",
      };
    case "live_stream":
      return {
        title: "Live streams aren't supported yet",
        fallbackMessage: "This link is a live stream, and live streams can't be transcribed yet. No credits were used.",
        nextStep: "Try again after the stream ends, or upload the recording.",
      };
    case "too_long":
      return {
        title: "This recording is longer than your limit",
        fallbackMessage: `This video or audio file is longer than the ${limitPhrase(limitSeconds)} for one transcription. No credits were used.`,
        nextStep: "Upload a shorter file, or check the limits for each plan.",
        link: PLANS_LINK,
      };
    case "no_speech":
      return {
        title: "No speech found",
        fallbackMessage: "We read the recording but found no meaningful speech in it (music or sound only). No credits were used.",
        nextStep: "Try a recording with spoken words.",
      };
    case "no_audio_track":
      return {
        title: "No audio in this video",
        fallbackMessage: "We read the video, but it has no audio track, so there is nothing to transcribe. No credits were used.",
        nextStep: "Try a version of the video that has sound.",
      };
    case "media_error":
      return {
        title: "This media couldn't be processed",
        fallbackMessage: "This media could not be decoded. The file may be damaged or in an unsupported format. No credits were used.",
        nextStep: "Export it again as MP3 or MP4, then upload it.",
      };
    case "quota_exceeded":
      return {
        title: "Your limit is reached",
        fallbackMessage: "You've used this period's transcriptions.",
        nextStep: "Limits reset on the date in the message. Allowances are on the plans page.",
        link: PLANS_LINK,
      };
    case "rate_limited":
      return {
        title: "Too many requests",
        fallbackMessage: "Too many requests in a short time.",
        nextStep: "Wait a minute, then try again.",
      };
    case "not_found":
      return {
        title: "Transcript not found",
        fallbackMessage: "No transcription was found for that job. It may have expired.",
        nextStep: "Submit the link or the file again to get a fresh transcript.",
      };
    case "asr_error":
      return {
        title: "Speech recognition failed",
        fallbackMessage: "We read the recording, but the speech-recognition step failed. That is a temporary fault on our side, not a problem with your link or file.",
        nextStep: "Failed jobs never use credits. Try again in a few minutes.",
      };
    case "internal":
      return {
        title: "Something went wrong on our side",
        fallbackMessage: "Something went wrong on our side.",
        nextStep: "Failed jobs never use credits. Try again in a few minutes.",
      };
    case "payment_required":
      return {
        title: "Not enough credits",
        fallbackMessage: "This account doesn't have enough credits for this transcript.",
        nextStep: "Check your plan and credits.",
        link: PLANS_LINK,
      };
    case "conflict":
      return {
        title: "This job is already in another state",
        fallbackMessage: "That job already has a result or is still running.",
        nextStep: "Refresh the page, or start a new transcript.",
      };
    case "file_too_large":
      return {
        title: "That file is too large",
        fallbackMessage: "This file is larger than the upload limit.",
        nextStep: "Upload a shorter or lower-bitrate copy of the file.",
      };
    case "unsupported_file":
      return {
        title: "This file type isn't supported",
        fallbackMessage: "This file type isn't supported.",
        nextStep: `Export it in one of these formats, then upload it. ${ACCEPTED_LABEL}`,
      };
    case "upstream_error":
      return {
        title: "A service we rely on is unavailable",
        fallbackMessage: "A service we rely on didn't respond.",
        nextStep: "Failed jobs never use credits. Try again in a few minutes.",
      };
    case "server_error":
      return {
        title: "Something went wrong on our side",
        fallbackMessage: "Something went wrong on our side.",
        nextStep: "Failed jobs never use credits. Try again in a few minutes.",
      };
    case "bad_request":
      return {
        title: "We couldn't use that request",
        fallbackMessage: "The request was missing something we need.",
        nextStep: "Check the link or file, then try again.",
      };
    case "network_error":
      return {
        title: "We couldn't reach the server",
        fallbackMessage: "The request didn't reach MuteScroll.",
        nextStep: "Check your connection, then try again.",
      };
    case "invalid_response":
      return {
        title: "Unexpected response",
        fallbackMessage: "We got a response we couldn't read.",
        nextStep: "Try again. If it keeps happening, email us.",
      };
    default: {
      const unreachable: never = code;
      throw new Error(`Unhandled error code: ${String(unreachable)}`);
    }
  }
}

function cleanMessage(raw: string): string {
  return reasonOnly(raw.replace(/\s+/g, " ").trim()).slice(0, 400);
}

/**
 * The API starts a failure with "Reason: <what happened>." and follows it with the charge and the
 * next step. Our title and next step already cover those, so only the reason sentence is kept.
 */
function reasonOnly(message: string): string {
  const reason = /^Reason:\s*(.+?[.!?])(?:\s|$)/.exec(message)?.[1];
  return reason === undefined ? message : reason.charAt(0).toUpperCase() + reason.slice(1);
}

function limitPhrase(limitSeconds: number | undefined): string {
  const limit = limitSeconds === undefined ? null : formatLimit(limitSeconds);
  return limit === null ? "limit" : `${limit} limit`;
}

/** "10-minute", "3-hour", "1-hour 30-minute": whole minutes, rounded down. Same wording as the API. */
function formatLimit(limitSeconds: number): string | null {
  if (!Number.isFinite(limitSeconds) || limitSeconds < 60) return null;
  const minutes = Math.floor(limitSeconds / 60);
  if (minutes < 60) return `${minutes}-minute`;
  const rest = minutes % 60;
  const hours = `${Math.floor(minutes / 60)}-hour`;
  return rest === 0 ? hours : `${hours} ${rest}-minute`;
}

function isHttpUrl(value: string): boolean {
  return /^https?:\/\//i.test(value);
}

/**
 * A chat job that was given a file instead of a link. The API reports it as `invalid_url`, and only such
 * a job carries an upload link with that code. The file has to go to that link: the upload box on this
 * page would start a separate transcript and leave this one waiting.
 */
function waitingForFile(uploadUrl: string): FailureView {
  return {
    title: "This one is waiting for your file",
    message: "It was started in a chat with a file, and a chat can't pass the file to MuteScroll. Nothing is wrong with the file, and no credits were used.",
    nextStep: "Send the audio or video file on its upload page, then reload this page.",
    offerUpload: false,
    retryable: false,
    link: { href: uploadUrl, label: "Open the upload page" },
  };
}

/**
 * Turns an API failure into user-facing copy. Job failures use our own reason (see
 * OWN_REASON_CODES). For every other code the API's message wins when it is present: the contract
 * guarantees it is safe to show. Our copy supplies the title, next step and links.
 */
export function describeFailure(failure: Failure): FailureView {
  const code: KnownErrorCode = isKnownErrorCode(failure.code) ? failure.code : codeFromStatus(failure.status);
  if (code === "invalid_url" && failure.uploadUrl !== undefined && isHttpUrl(failure.uploadUrl)) return waitingForFile(failure.uploadUrl);
  const copy = copyFor(code, failure.limitSeconds);
  const serverMessage = OWN_REASON_CODES.has(code) ? "" : cleanMessage(failure.message);
  const offerUpload = UPLOAD_CODES.has(code) || (failure.uploadUrl !== undefined && failure.uploadUrl !== "");
  return {
    title: copy.title,
    message: serverMessage === "" ? copy.fallbackMessage : serverMessage,
    nextStep: copy.nextStep,
    offerUpload,
    retryable: RETRYABLE_CODES.has(code),
    link: copy.link ?? null,
  };
}
