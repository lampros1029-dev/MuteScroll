import type { Job, JobClient, JobPatch, JobSummary, NewJob } from "./types.js";

/** Jobs grouped for the admin client report. `day` is UTC `YYYY-MM-DD`. */
export interface JobClientFact {
  readonly day: string;
  readonly client: JobClient;
  readonly count: number;
}

export interface CreateOrReuseResult {
  readonly job: Job;
  /** False when a live job already existed for the dedupe key and was returned instead. */
  readonly created: boolean;
}

export interface PageRequest {
  readonly limit: number;
  readonly offset: number;
}

/** Thrown when a failed job cannot be re-queued because another live job already holds its dedupe key. */
export class LiveJobConflictError extends Error {
  constructor() {
    super("another live job holds this dedupe key");
    this.name = "LiveJobConflictError";
  }
}

/** Persistence for transcription jobs: in memory, or Postgres when DATABASE_URL is set. */
export interface JobStore {
  /** Atomic: at most one live (queued, running or succeeded) job per dedupe key. */
  createOrReuse(input: NewJob): Promise<CreateOrReuseResult>;
  get(id: string): Promise<Job | undefined>;
  update(id: string, patch: JobPatch): Promise<Job | undefined>;
  /** Moves a failed job back to queued for an upload continuation. Undefined when it is not failed. */
  requeueFailed(id: string): Promise<Job | undefined>;
  /** A live job for this dedupe key, if one exists. Failed jobs are never reused. */
  findReusable(key: string): Promise<Job | undefined>;
  /** The jobs an account created, plus every job of `teamOwnerId`'s team when given. Newest first. */
  listForUser(userId: string, page: PageRequest, teamOwnerId?: string | null): Promise<JobSummary[]>;
  /** Deletes a succeeded or failed job. False when it is unknown or still queued or running. */
  removeFinished(id: string): Promise<boolean>;
  /** Deletes every job owned by the user, including ones that are still running. */
  removeForUser(userId: string): Promise<void>;
  /** Removes expired jobs. Returns how many were removed. */
  pruneExpired(): Promise<number>;
  /** Every stored job, including ones past their expiry until prune, grouped by day and client. */
  listClientFacts(): Promise<JobClientFact[]>;
}
