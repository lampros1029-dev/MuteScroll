import type { OAuthStore } from "../oauth/types.js";
import type { WorkerErrorCode } from "../worker/types.js";
import { deriveClientLabel, type ClientLabel } from "./client.js";
import type { Job } from "./types.js";

/** How a job ended: `succeeded`, or the worker's failure code. */
export type JobOutcome = "succeeded" | WorkerErrorCode;

/** Jobs that ended one way, for one client, on one UTC day (`YYYY-MM-DD`). */
export interface JobOutcomeCount {
  readonly day: string;
  readonly outcome: string;
  readonly client: string;
  readonly count: number;
}

export interface JobOutcomeKey {
  readonly day: string;
  readonly outcome: JobOutcome;
  readonly client: ClientLabel;
}

/**
 * Per-day counters of terminal job outcomes. They are kept apart from the jobs themselves,
 * so they survive job expiry. In memory, or Postgres when DATABASE_URL is set.
 */
export interface JobOutcomeStore {
  /** Adds one to the counter for this day, outcome and client. */
  record(key: JobOutcomeKey): Promise<void>;
  /** Counters for `sinceDay` and later, ordered by day, outcome, client. */
  listSince(sinceDay: string): Promise<JobOutcomeCount[]>;
}

export class MemoryJobOutcomeStore implements JobOutcomeStore {
  private readonly counts = new Map<string, JobOutcomeCount>();

  async record(key: JobOutcomeKey): Promise<void> {
    const id = `${key.day}|${key.outcome}|${key.client}`;
    const existing = this.counts.get(id);
    this.counts.set(id, { day: key.day, outcome: key.outcome, client: key.client, count: (existing?.count ?? 0) + 1 });
  }

  async listSince(sinceDay: string): Promise<JobOutcomeCount[]> {
    return [...this.counts.values()]
      .filter((row) => row.day >= sinceDay)
      .sort((a, b) => a.day.localeCompare(b.day) || a.outcome.localeCompare(b.outcome) || a.client.localeCompare(b.client));
  }
}

/** UTC `YYYY-MM-DD` for an epoch time. */
export function utcDay(epochMs: number): string {
  return new Date(epochMs).toISOString().slice(0, 10);
}

/** Counts one finished job under the day it ended and the same client label the job-clients report uses. */
export async function recordJobOutcome(
  stores: { readonly jobOutcomes: JobOutcomeStore; readonly oauth: OAuthStore },
  job: Job,
  outcome: JobOutcome,
  now: number,
): Promise<void> {
  const oauthClientId = job.client.oauthClientId;
  const oauth = oauthClientId === null ? undefined : await stores.oauth.findClient(oauthClientId);
  const client = deriveClientLabel({
    source: job.client.source,
    clientName: job.client.clientName,
    oauthClientName: oauth?.name ?? null,
    redirectUris: oauth?.redirectUris ?? [],
    userAgent: job.client.userAgent,
  });
  await stores.jobOutcomes.record({ day: utcDay(now), outcome, client });
}
