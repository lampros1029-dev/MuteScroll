import { randomUUID } from "node:crypto";

import { viewerOf, type Caller, type Viewer } from "../caller.js";
import type { Billing } from "../billing/billing.js";
import { planDefinition } from "../billing/plans.js";
import type { UserRecord, UserStore } from "../accounts/types.js";
import type { UploadTokenStore } from "../upload/tokens.js";
import type { WorkerTarget } from "../worker/types.js";
import { canDelete, canView } from "./ownership.js";
import { LiveJobConflictError, type CreateOrReuseResult, type JobStore, type PageRequest } from "./job-store.js";
import type { JobRunner } from "./job-runner.js";
import { UNKNOWN_JOB_CLIENT } from "./client.js";
import type { Job, JobClient, JobSummary } from "./types.js";

export type RequestOutcome =
  | { readonly kind: "job"; readonly job: Job }
  | { readonly kind: "quota_exceeded"; readonly resetAt: number };

export type UploadStart = "accepted" | "not_found" | "not_failed" | "quota_exceeded";

export type DeleteOutcome = "deleted" | "in_progress" | "not_found" | "forbidden";

/** A staged upload. `cleanup` removes its temp directory. */
export interface UploadFile {
  readonly path: string;
  readonly cleanup: () => Promise<void>;
}

export interface UrlRequest {
  readonly canonicalUrl: string;
  readonly platform: string;
  readonly language: string;
  readonly caller: Caller;
  readonly client?: JobClient;
}

export interface TranscriptionServiceDeps {
  readonly store: JobStore;
  readonly runner: JobRunner;
  readonly billing: Billing;
  readonly users: UserStore;
  readonly uploads: UploadTokenStore;
  readonly now: () => number;
  readonly sleep: (ms: number) => Promise<void>;
  /** Server-wide cap on media length (MEDIA_MAX_SECONDS). Plans can only lower it. */
  readonly mediaMaxSeconds: number;
  /** The caller for an account as of now, with its team membership applied. Defaults to the account alone. */
  readonly callerFor?: (user: UserRecord) => Promise<Caller>;
}

interface StartInput {
  readonly jobId: string;
  readonly key: string;
  readonly platform: string;
  readonly language: string;
  readonly caller: Caller;
  readonly target: WorkerTarget;
  readonly cleanup?: () => Promise<void>;
  readonly client: JobClient;
}

/**
 * Coordinates jobs for MCP tools and REST routes: dedupe, billing holds, upload continuation and
 * ownership lookups. The runner only executes work.
 */
export class TranscriptionService {
  constructor(private readonly deps: TranscriptionServiceDeps) {}

  /** Starts a transcription of a URL, or joins an identical live one. Only new work holds credits. */
  async request(input: UrlRequest): Promise<RequestOutcome> {
    const key = dedupeKeyFor(input.caller, input.canonicalUrl, input.language);
    const reused = await this.deps.store.findReusable(key);
    if (reused !== undefined) return { kind: "job", job: reused };
    return this.start({
      jobId: newJobId(),
      key,
      platform: input.platform,
      language: input.language,
      caller: input.caller,
      target: { kind: "url", url: input.canonicalUrl },
      client: input.client ?? UNKNOWN_JOB_CLIENT,
    });
  }

  /** Starts a transcription of an uploaded file as a new job. Uploads are never deduped. */
  async startFileJob(caller: Caller, file: UploadFile, client: JobClient = UNKNOWN_JOB_CLIENT): Promise<RequestOutcome> {
    const jobId = newJobId();
    return this.start({
      jobId,
      key: `upload|${jobId}`,
      platform: "upload",
      language: "auto",
      caller,
      target: { kind: "file", path: file.path },
      cleanup: file.cleanup,
      client,
    });
  }

  /** Continues a failed job with an uploaded file under the same job_id (PRD 14). The owner pays. */
  async continueFailedJob(jobId: string, file: UploadFile, clientKey: string): Promise<UploadStart> {
    const job = await this.deps.store.get(jobId);
    if (job === undefined) return "not_found";
    if (job.status !== "failed") return "not_failed";
    const payer = await this.payerFor(job, clientKey);
    if (payer === undefined) return "not_found";
    const outcome = await this.deps.billing.hold(payer, jobId);
    if (!outcome.ok) return "quota_exceeded";
    const requeued = await this.requeue(jobId);
    if (requeued === undefined) {
      await outcome.hold.settle(0);
      return "not_failed";
    }
    this.deps.uploads.revokeForJob(jobId);
    this.deps.runner.submit(requeued, {
      target: { kind: "file", path: file.path },
      language: requeued.language,
      maxSeconds: this.maxSecondsFor(payer),
      settle: outcome.hold.settle,
      cleanup: file.cleanup,
    });
    return "accepted";
  }

  get(jobId: string): Promise<Job | undefined> {
    return this.deps.store.get(jobId);
  }

  /** The job when the viewer may read it. Unknown and someone else's jobs look the same (404, never 403). */
  async getVisible(jobId: string, viewer: Viewer): Promise<Job | undefined> {
    const job = await this.deps.store.get(jobId);
    return job !== undefined && canView(job, viewer) ? job : undefined;
  }

  /** Polls until the job is terminal or `timeoutMs` passes. Returns the latest snapshot. */
  async waitForSettled(jobId: string, timeoutMs: number, pollMs: number): Promise<Job | undefined> {
    const deadline = this.deps.now() + timeoutMs;
    for (;;) {
      const job = await this.deps.store.get(jobId);
      const remaining = deadline - this.deps.now();
      if (job === undefined || isTerminal(job) || remaining <= 0) return job;
      await this.deps.sleep(Math.min(pollMs, remaining));
    }
  }

  /** Issues a fresh one-time upload link for a failed job. Older links for that job are revoked. */
  issueUploadToken(jobId: string): string {
    this.deps.uploads.revokeForJob(jobId);
    return this.deps.uploads.issue(jobId);
  }

  /** The longest video this caller can transcribe in one request, in seconds. */
  maxVideoSecondsFor(caller: Caller): number {
    return this.maxSecondsFor(caller);
  }

  /** The person's own jobs, plus their team's shared library while they are in one. */
  listLibrary(caller: Extract<Caller, { kind: "account" }>, page: PageRequest): Promise<JobSummary[]> {
    return this.deps.store.listForUser(caller.userId, page, viewerOf(caller).teamOwnerId ?? null);
  }

  /**
   * Deletes a finished job the viewer created (or an anonymous job they hold the id of). A team owner
   * may also delete any job in the team's library; a teammate may only read it. Running jobs cannot be deleted.
   */
  async deleteJob(jobId: string, viewer: Viewer): Promise<DeleteOutcome> {
    const job = await this.getVisible(jobId, viewer);
    if (job === undefined) return "not_found";
    if (!canDelete(job, viewer)) return "forbidden";
    if (await this.deps.store.removeFinished(jobId)) return "deleted";
    return (await this.deps.store.get(jobId)) === undefined ? "not_found" : "in_progress";
  }

  private async start(input: StartInput): Promise<RequestOutcome> {
    const outcome = await this.deps.billing.hold(input.caller, input.jobId);
    if (!outcome.ok) return { kind: "quota_exceeded", resetAt: outcome.resetAt };
    let created: CreateOrReuseResult;
    try {
      created = await this.deps.store.createOrReuse({
        id: input.jobId,
        key: input.key,
        language: input.language,
        platform: input.platform,
        ownerUserId: input.caller.kind === "account" ? input.caller.userId : null,
        teamOwnerId: viewerOf(input.caller).teamOwnerId ?? null,
        client: input.client,
      });
    } catch (error) {
      await outcome.hold.settle(0).catch(() => undefined);
      throw error;
    }
    if (!created.created) {
      // Another request created the job between our lookup and insert: give the hold back.
      await outcome.hold.settle(0);
      return { kind: "job", job: created.job };
    }
    this.deps.runner.submit(created.job, {
      target: input.target,
      language: input.language,
      maxSeconds: this.maxSecondsFor(input.caller),
      settle: outcome.hold.settle,
      cleanup: input.cleanup,
    });
    return { kind: "job", job: created.job };
  }

  private async requeue(jobId: string): Promise<Job | undefined> {
    try {
      return await this.deps.store.requeueFailed(jobId);
    } catch (error) {
      if (error instanceof LiveJobConflictError) return undefined;
      throw error;
    }
  }

  private maxSecondsFor(caller: Caller): number {
    // Without an account a caller gets the Free plan's length limit, never more than a free account.
    if (caller.kind === "anonymous") return Math.min(this.deps.mediaMaxSeconds, planDefinition("free").maxVideoSeconds);
    if (caller.operator) return this.deps.mediaMaxSeconds;
    return Math.min(this.deps.mediaMaxSeconds, planDefinition(caller.plan).maxVideoSeconds);
  }

  /**
   * Anonymous jobs are paid by whoever continues them; account jobs by the person who created them,
   * from the team pool only if they are still an active member now.
   */
  private async payerFor(job: Job, clientKey: string): Promise<Caller | undefined> {
    if (job.ownerUserId === null) return { kind: "anonymous", clientKey };
    const owner = await this.deps.users.findById(job.ownerUserId);
    if (owner === undefined) return undefined;
    if (this.deps.callerFor !== undefined) return this.deps.callerFor(owner);
    return { kind: "account", userId: owner.id, plan: owner.plan, operator: owner.isOperator };
  }
}

/**
 * Anonymous requests share one dedupe scope; each account has its own, so jobs never cross owners.
 * The people of one team share a scope, because they share the credits and the library: a teammate
 * asking for the same link joins the live job instead of paying twice. The team scope is separate
 * from the owner's personal one, so only jobs marked as the team's are ever joined.
 */
export function dedupeKeyFor(caller: Caller, canonicalUrl: string, language: string): string {
  const team = viewerOf(caller).teamOwnerId ?? null;
  const scope = caller.kind !== "account" ? "anonymous" : team !== null ? `team:${team}` : `user:${caller.userId}`;
  return `${scope}|${canonicalUrl}|${language}`;
}

export function isTerminal(job: Job): boolean {
  return job.status === "succeeded" || job.status === "failed";
}

function newJobId(): string {
  return `job_${randomUUID()}`;
}
