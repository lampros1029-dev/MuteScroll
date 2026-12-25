import { hasUnlimitedCredits } from "../accounts/entitlement.js";
import type { ApiKeyRecord, UserRecord } from "../accounts/types.js";
import { includedSeats, type PlanDefinition } from "../billing/plans.js";
import type { Transcription } from "../export/model.js";
import { partialOf } from "../jobs/partial.js";
import type { JobSummary } from "../jobs/types.js";
import type { TeamView } from "../teams/view.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";

export function isoTime(epochMs: number): string {
  return new Date(epochMs).toISOString();
}

export interface CreditsView {
  readonly remaining: number;
  readonly allowance: number;
  readonly used: number;
  readonly bonus: number;
  readonly resetsAt: number;
}

/**
 * GET /v1/me, also returned by sign-up and log-in. `plan` is the account's own plan. For an active
 * team member `credits` is the team's pool, and `team` says whose team it is. When `unlimited` is true
 * the credits figures are only a finite stand-in: no run is refused.
 */
export function meView(user: UserRecord, credits: CreditsView, team: TeamView = null) {
  return {
    email: user.email,
    email_verified: user.emailVerifiedAt !== null,
    plan: user.plan,
    billing_interval: user.billingInterval,
    unlimited: hasUnlimitedCredits(user),
    credits: {
      remaining: credits.remaining,
      allowance: credits.allowance,
      used: credits.used,
      bonus: credits.bonus,
      resets_at: isoTime(credits.resetsAt),
    },
    seats: { included: includedSeats(user.plan), extra: user.extraSeats },
    team,
    created_at: isoTime(user.createdAt),
  };
}

/** The REST Transcription object: the worker result, with its `source` block exposed as `metadata`. */
export function transcriptionView(result: WorkerTranscript, creditsCharged: number): Transcription {
  return {
    metadata: {
      platform: result.source.platform,
      content_type: result.source.content_type ?? null,
      title: result.source.title ?? null,
      author: result.source.author ?? null,
      duration_seconds: result.source.duration_seconds ?? null,
    },
    language: result.language ?? null,
    method: result.method,
    transcript_text: result.transcript_text,
    segments: result.segments.map((segment) => ({
      start: segment.start,
      end: segment.end,
      speaker: segment.speaker ?? null,
      text: segment.text,
    })),
    uncertain_spans: result.uncertain_spans,
    on_screen_references: result.on_screen_references,
    credits_charged: creditsCharged,
    partial: partialOf(result),
  };
}

export function libraryItemView(item: JobSummary) {
  return {
    id: item.id,
    title: item.title,
    platform: item.platform,
    created_at: isoTime(item.createdAt),
    status: item.status,
  };
}

export function apiKeyView(record: ApiKeyRecord) {
  return {
    id: record.id,
    prefix: record.prefix,
    created_at: isoTime(record.createdAt),
    last_used_at: record.lastUsedAt === null ? null : isoTime(record.lastUsedAt),
  };
}

export function planView(plan: PlanDefinition) {
  return {
    id: plan.id,
    name: plan.name,
    monthly_credits: plan.monthlyCredits,
    max_video_minutes: Math.round(plan.maxVideoSeconds / 60),
    price_usd_monthly: plan.priceUsdMonthly,
  };
}

/**
 * The public link a URL job read, for the website's "open the video at this second" timestamps. Taken from the
 * job's dedupe key (`scope|canonical URL|language`). Null for uploads and for anything that is not http(s).
 * Only the REST job view carries it; MCP tool output and exports do not.
 */
export function sourceUrlOf(job: { readonly platform: string | null; readonly key: string }): string | null {
  if (job.platform !== "public") return null;
  const first = job.key.indexOf("|");
  const last = job.key.lastIndexOf("|");
  if (first < 0 || last <= first) return null;
  const candidate = job.key.slice(first + 1, last);
  try {
    const url = new URL(candidate);
    return url.protocol === "https:" || url.protocol === "http:" ? url.toString() : null;
  } catch {
    return null;
  }
}
