import { parseVideoUrl } from "@mutescroll/shared";

import { rateKeyFor, type Caller } from "../../caller.js";
import { transcribeLimiterFor, type AppContext } from "../../context.js";
import { normalizeLanguage } from "../../jobs/language.js";
import type { JobClient } from "../../jobs/types.js";
import { logEvent } from "../../log.js";
import { jobOutput } from "../job-output.js";
import { failureOutput } from "../output.js";
import type { ToolOutput } from "../schemas.js";
import { isFileReference } from "./file-reference.js";

export { normalizeLanguage };

export interface TranscribeArgs {
  readonly url: string;
  readonly language?: string | undefined;
}

const POLL_INTERVAL_MS = 250;

/**
 * `transcribe_video`: validate first (no work for bad input), then rate-limit, then dedupe or start a job.
 * Waits up to `toolWaitMs` for a result; otherwise returns `processing` with a job_id.
 *
 * A file where the link goes (a chat attachment, a path, a file name) gets a job that waits for the
 * one-time upload. An http(s) link that is refused does not.
 */
export async function runTranscribeVideo(ctx: AppContext, caller: Caller, args: TranscribeArgs, client: JobClient): Promise<ToolOutput> {
  const plansUrl = ctx.config.plansUrl;

  const parsed = parseVideoUrl(args.url);
  if (!parsed.ok && !isFileReference(args.url)) return failureOutput(parsed.code, { plansUrl });

  const language = normalizeLanguage(args.language);
  if (language === null) return failureOutput("invalid_language", { plansUrl });

  const limit = transcribeLimiterFor(ctx, caller).hit(rateKeyFor(caller));
  if (!limit.allowed) {
    return failureOutput("rate_limited", { plansUrl, retryAfterSeconds: Math.ceil(limit.retryAfterMs / 1000) });
  }

  if (!parsed.ok) return awaitUpload(ctx, caller, language, client);

  const outcome = await ctx.service.request({ canonicalUrl: parsed.canonicalUrl, platform: parsed.platform, language, caller, client });
  if (outcome.kind === "quota_exceeded") {
    return failureOutput("quota_exceeded", { plansUrl, resetsAt: new Date(outcome.resetAt) });
  }

  const latest = await ctx.service.waitForSettled(outcome.job.id, ctx.config.toolWaitMs, POLL_INTERVAL_MS);
  return jobOutput(ctx, latest ?? outcome.job, await ctx.billing.remaining(caller), caller);
}

/**
 * No credit is held, but an account without one is told now instead of after sending the whole file.
 * An anonymous upload is paid by the address that sends the file, which can differ from the address of
 * this call (a hosted chat), so its credits are checked at the upload only.
 */
async function awaitUpload(ctx: AppContext, caller: Caller, language: string, client: JobClient): Promise<ToolOutput> {
  if (caller.kind === "account" && (await ctx.billing.remaining(caller)) < 1) {
    return failureOutput("quota_exceeded", { plansUrl: ctx.config.plansUrl, resetsAt: new Date(ctx.billing.resetAt(caller)) });
  }
  const job = await ctx.service.createAwaitingUpload(caller, language, client);
  logEvent("job.upload_required", { job_id: job.id });
  return jobOutput(ctx, job, undefined, caller);
}
