import type { OAuthStore } from "../oauth/types.js";
import type { WorkerErrorCode } from "../worker/types.js";
import { deriveClientLabel, type ClientLabel } from "./client.js";
import type { Job, JobClient } from "./types.js";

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

/** MCP calls that were answered with a failure, for one reason and one client, on one UTC day. */
export interface FailedCallCount {
  readonly day: string;
  readonly reason: string;
  readonly client: string;
  readonly count: number;
}

/** Failed calls share the counters of the jobs. This in front of the reason keeps the two apart. */
export const FAILED_CALL_PREFIX = "call:";

/**
 * Per-day counters of terminal job outcomes and of failed MCP calls. They are kept apart from the jobs
 * themselves, so they survive job expiry. In memory, or Postgres when DATABASE_URL is set.
 */
export interface JobOutcomeStore {
  /** Adds one to the counter for this day, outcome and client. */
  record(key: JobOutcomeKey): Promise<void>;
  /** Counters for `sinceDay` and later, ordered by day, outcome, client. */
  listSince(sinceDay: string): Promise<JobOutcomeCount[]>;
  /** Adds `count` to the counter for this day, reason and client. */
  addFailedCalls(row: FailedCallCount): Promise<void>;
  /** Failed calls for `sinceDay` and later, ordered by day, reason, client. */
  listFailedCallsSince(sinceDay: string): Promise<FailedCallCount[]>;
}

/** Splits the rows of the shared counters into finished jobs and failed calls. */
export function jobRows(rows: readonly JobOutcomeCount[]): JobOutcomeCount[] {
  return rows.filter((row) => !row.outcome.startsWith(FAILED_CALL_PREFIX));
}

export function failedCallRows(rows: readonly JobOutcomeCount[]): FailedCallCount[] {
  return rows
    .filter((row) => row.outcome.startsWith(FAILED_CALL_PREFIX))
    .map(({ day, outcome, client, count }) => ({ day, reason: outcome.slice(FAILED_CALL_PREFIX.length), client, count }));
}

export class MemoryJobOutcomeStore implements JobOutcomeStore {
  private readonly counts = new Map<string, JobOutcomeCount>();

  async record(key: JobOutcomeKey): Promise<void> {
    this.add(key.day, key.outcome, key.client, 1);
  }

  async listSince(sinceDay: string): Promise<JobOutcomeCount[]> {
    return jobRows(this.rowsSince(sinceDay));
  }

  async addFailedCalls(row: FailedCallCount): Promise<void> {
    this.add(row.day, `${FAILED_CALL_PREFIX}${row.reason}`, row.client, row.count);
  }

  async listFailedCallsSince(sinceDay: string): Promise<FailedCallCount[]> {
    return failedCallRows(this.rowsSince(sinceDay));
  }

  private add(day: string, outcome: string, client: string, count: number): void {
    const id = `${day}|${outcome}|${client}`;
    this.counts.set(id, { day, outcome, client, count: (this.counts.get(id)?.count ?? 0) + count });
  }

  private rowsSince(sinceDay: string): JobOutcomeCount[] {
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
  await stores.jobOutcomes.record({ day: utcDay(now), outcome, client: await clientLabel(stores.oauth, job.client) });
}

/** The label of the app behind a request or a job. It looks up the name an OAuth client registered with. */
export async function clientLabel(oauthStore: OAuthStore, client: JobClient): Promise<ClientLabel> {
  const oauth = client.oauthClientId === null ? undefined : await oauthStore.findClient(client.oauthClientId);
  return deriveClientLabel({
    source: client.source,
    clientName: client.clientName,
    oauthClientName: oauth?.name ?? null,
    redirectUris: oauth?.redirectUris ?? [],
    userAgent: client.userAgent,
  });
}
