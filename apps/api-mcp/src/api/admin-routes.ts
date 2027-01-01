import type { IncomingMessage, ServerResponse } from "node:http";

import { safeEqual } from "../accounts/secrets.js";
import type { AppContext } from "../context.js";
import { headerString } from "../http/headers.js";
import { sendJson } from "../http/respond.js";
import { deriveClientLabel, type ClientLabel } from "../jobs/client.js";
import { utcDay } from "../jobs/job-outcomes.js";
import { ApiError } from "./errors.js";

const BEARER = /^Bearer\s+(\S+)$/i;

interface ClientTotal {
  readonly day: string;
  readonly label: ClientLabel;
  readonly count: number;
}

const DAY_MS = 24 * 60 * 60 * 1000;
const OUTCOME_DAYS_DEFAULT = 14;
const OUTCOME_DAYS_MAX = 90;

interface DayTotal {
  readonly day: string;
  readonly total: number;
  readonly succeeded: number;
  readonly failed: number;
}

function requireAdminToken(req: IncomingMessage, ctx: AppContext): void {
  requireBearerToken(req, ctx.config.adminStatsToken);
}

/**
 * Bearer check for operator-only endpoints. Unset token: 404, so the path does not reveal itself.
 * Missing or wrong token: 401. The comparison takes the same time whatever the token.
 */
export function requireBearerToken(req: IncomingMessage, configured: string | undefined): void {
  if (configured === undefined || configured.trim() === "") throw new ApiError(404, "not_found", "No such endpoint.");
  const presented = BEARER.exec(headerString(req.headers.authorization) ?? "")?.[1];
  if (presented === undefined || !safeEqual(presented, configured)) {
    throw new ApiError(401, "unauthorized", "The admin token is not valid.");
  }
}

/**
 * GET /v1/admin/job-outcomes?days=N. 404 when ADMIN_STATS_TOKEN is unset.
 * Counts of finished jobs per UTC day, outcome (`succeeded` or the failure code) and client label,
 * for today and the N-1 days before it. N defaults to 14 and is held between 1 and 90.
 * `failed_calls` counts every MCP call that got a failure as its answer, by reason. Some never became a
 * job, and a job that failed is in both lists, so the two are not added up.
 */
export async function jobOutcomeStats(req: IncomingMessage, res: ServerResponse, ctx: AppContext, query: URLSearchParams): Promise<void> {
  requireAdminToken(req, ctx);
  const days = outcomeDays(query.get("days"));
  const since = utcDay(ctx.now() - (days - 1) * DAY_MS);
  const outcomes = await ctx.stores.jobOutcomes.listSince(since);
  await ctx.failedCalls.flush();
  const failedCalls = await ctx.stores.jobOutcomes.listFailedCallsSince(since);

  const byDay = new Map<string, DayTotal>();
  for (const row of outcomes) {
    const current = byDay.get(row.day) ?? { day: row.day, total: 0, succeeded: 0, failed: 0 };
    const succeeded = row.outcome === "succeeded" ? row.count : 0;
    byDay.set(row.day, {
      day: row.day,
      total: current.total + row.count,
      succeeded: current.succeeded + succeeded,
      failed: current.failed + row.count - succeeded,
    });
  }
  const totals = [...byDay.values()].sort((a, b) => a.day.localeCompare(b.day));
  sendJson(res, 200, { days, since, outcomes, totals, failed_calls: failedCalls });
}

function outcomeDays(raw: string | null): number {
  if (raw === null) return OUTCOME_DAYS_DEFAULT;
  if (!/^\d{1,4}$/.test(raw)) throw new ApiError(400, "invalid_request", "days must be a whole number.");
  return Math.min(OUTCOME_DAYS_MAX, Math.max(1, Number(raw)));
}

/** GET /v1/admin/job-clients. 404 when ADMIN_STATS_TOKEN is unset. */
export async function jobClientStats(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  requireAdminToken(req, ctx);

  const facts = await ctx.stores.jobs.listClientFacts();
  const oauthClients = new Map<string, { readonly name: string; readonly redirectUris: readonly string[] }>();
  for (const fact of facts) {
    const id = fact.client.oauthClientId;
    if (id === null || oauthClients.has(id)) continue;
    const client = await ctx.stores.oauth.findClient(id);
    if (client !== undefined) oauthClients.set(id, { name: client.name, redirectUris: client.redirectUris });
  }

  const totals = new Map<string, ClientTotal>();
  for (const fact of facts) {
    const oauth = fact.client.oauthClientId === null ? undefined : oauthClients.get(fact.client.oauthClientId);
    const label = deriveClientLabel({
      source: fact.client.source,
      clientName: fact.client.clientName,
      oauthClientName: oauth?.name ?? null,
      redirectUris: oauth?.redirectUris ?? [],
      userAgent: fact.client.userAgent,
    });
    const key = `${fact.day}|${label}`;
    const existing = totals.get(key);
    if (existing === undefined) totals.set(key, { day: fact.day, label, count: fact.count });
    else totals.set(key, { day: fact.day, label, count: existing.count + fact.count });
  }

  const clients = [...totals.values()].sort((a, b) => a.day.localeCompare(b.day) || a.label.localeCompare(b.label));
  sendJson(res, 200, { clients });
}
