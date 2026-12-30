import type { IncomingMessage, ServerResponse } from "node:http";

import { safeEqual } from "../accounts/secrets.js";
import type { AppContext } from "../context.js";
import { headerString } from "../http/headers.js";
import { sendJson } from "../http/respond.js";
import type { RelayMetadata } from "../relay/coordinator.js";
import { acceptUpload, fileNameFromHeader } from "../upload/accept.js";
import { isWorkerErrorCode } from "../worker/errors.js";
import { objectBody, readJsonRequest } from "./body.js";
import { ApiError } from "./errors.js";

const BEARER = /^Bearer\s+(\S+)$/i;
const REASON = /^[a-z0-9_]{1,32}$/;
/** Longest title or author kept, in characters, after decoding. */
const METADATA_MAX_CHARS = 300;
/** Longest encoded metadata header read. Anything longer is ignored. */
const METADATA_HEADER_MAX = 2000;
/** Any length the header can carry (eleven days). It is never billed past the run's limit. */
const MAX_DURATION_SECONDS = 999_999;

/** 404 while the relay is off, so the routes do not exist for anyone; 401 without the right token. */
export function requireRelayToken(req: IncomingMessage, ctx: AppContext): void {
  const configured = ctx.config.relay.token;
  if (configured === undefined) throw new ApiError(404, "not_found", "No such endpoint.");
  const presented = BEARER.exec(headerString(req.headers.authorization) ?? "")?.[1];
  if (presented === undefined || !safeEqual(presented, configured)) {
    throw new ApiError(401, "unauthorized", "The relay token is not valid.");
  }
}

/** GET /v1/relay/next. 200 with one claimed job, or 204 after the poll wait with nothing to do. */
export async function relayNext(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  requireRelayToken(req, ctx);
  const assignment = await ctx.relay.next((cancel) => res.once("close", cancel));
  if (assignment === undefined) {
    if (!res.writableEnded && !res.destroyed) res.writeHead(204, { "cache-control": "no-store" }).end();
    return;
  }
  sendJson(res, 200, assignment);
}

/**
 * POST /v1/relay/jobs/:id/result. The raw body is the audio file, checked like an upload
 * (X-Filename extension, Content-Type, size cap, magic bytes). Optional X-Relay-Title, X-Relay-Author
 * (percent-encoded UTF-8) and X-Relay-Duration (seconds) are untrusted and only fill the metadata.
 */
export async function relayResult(req: IncomingMessage, res: ServerResponse, ctx: AppContext, jobId: string): Promise<void> {
  requireRelayToken(req, ctx);
  // Checked before reading the body, so a stray upload is refused without streaming it.
  if (!ctx.relay.isClaimed(jobId)) throw await notWaiting(ctx, jobId);
  const accepted = await acceptUpload({
    body: req,
    fileName: fileNameFromHeader(req.headers["x-filename"]),
    contentType: headerString(req.headers["content-type"]),
    contentLength: Number(req.headers["content-length"] ?? 0),
    maxBytes: ctx.config.maxUploadBytes,
  });
  if (!accepted.ok) {
    if (accepted.reason === "too_large") throw new ApiError(413, "too_large", "The audio file is too large.");
    if (accepted.reason === "interrupted") throw new ApiError(400, "invalid_request", "The upload was interrupted.");
    throw new ApiError(415, "unsupported_media_type", "This file type is not supported.");
  }
  if (!ctx.relay.complete(jobId, accepted.staged, readMetadata(req))) {
    await accepted.staged.cleanup();
    throw await notWaiting(ctx, jobId);
  }
  sendJson(res, 202, { status: "accepted" });
}

/** POST /v1/relay/jobs/:id/fail with `{ code, reason }`. The job fails with that worker code. */
export async function relayFail(req: IncomingMessage, res: ServerResponse, ctx: AppContext, jobId: string): Promise<void> {
  requireRelayToken(req, ctx);
  const body = objectBody(await readJsonRequest(req, ctx.config.jsonMaxBodyBytes), ["code", "reason"]);
  const { code, reason } = body;
  if (!isWorkerErrorCode(code)) throw new ApiError(400, "invalid_request", "Field \"code\" must be a worker error code.");
  if (typeof reason !== "string" || !REASON.test(reason)) {
    throw new ApiError(400, "invalid_request", "Field \"reason\" must match [a-z0-9_]{1,32}.");
  }
  if (!(await ctx.relay.fail(jobId, code, reason))) throw await notWaiting(ctx, jobId);
  sendJson(res, 200, { status: "failed" });
}

/** 404 for a job that does not exist, 409 for one that is not waiting for the relay. */
async function notWaiting(ctx: AppContext, jobId: string): Promise<ApiError> {
  const job = await ctx.store.get(jobId);
  return job === undefined
    ? new ApiError(404, "not_found", "No such job.")
    : new ApiError(409, "not_waiting", "This job is not waiting for the relay.");
}

function readMetadata(req: IncomingMessage): RelayMetadata {
  return {
    title: metadataText(req.headers["x-relay-title"]),
    author: metadataText(req.headers["x-relay-author"]),
    durationSeconds: metadataDuration(req.headers["x-relay-duration"]),
  };
}

/** Decoded, control characters removed, trimmed and capped. A malformed value is ignored. */
function metadataText(raw: string | string[] | undefined): string | null {
  const value = headerString(raw);
  if (value === undefined || value.length > METADATA_HEADER_MAX) return null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(value);
  } catch {
    return null;
  }
  // eslint-disable-next-line no-control-regex
  const clean = decoded.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ").replace(/\s+/g, " ").trim();
  return clean === "" ? null : Array.from(clean).slice(0, METADATA_MAX_CHARS).join("");
}

function metadataDuration(raw: string | string[] | undefined): number | null {
  const value = headerString(raw);
  if (value === undefined || !/^\d{1,6}(\.\d{1,3})?$/.test(value)) return null;
  const seconds = Number(value);
  return seconds > 0 && seconds <= MAX_DURATION_SECONDS ? seconds : null;
}
