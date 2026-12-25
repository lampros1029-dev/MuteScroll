import type { PartialLimit } from "../export/model.js";
import { logEvent } from "../log.js";
import { MediaWorkerError } from "../worker/errors.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";
import type { MediaWorker, WorkerErrorCode, WorkerTarget } from "../worker/types.js";
import type { JobOutcome } from "./job-outcomes.js";
import type { JobStore } from "./job-store.js";
import { replacesPartial } from "./partial.js";
import type { Job, JobPatch } from "./types.js";

const SETTLE_ATTEMPTS = 3;
const RESTORE_ATTEMPTS = 3;

/** The partial transcript a continued run starts from. The job goes back to it unless the run gets at least as far. */
export interface PreviousTranscript {
  readonly result: WorkerTranscript;
  readonly creditsCharged: number;
}

export interface JobSource {
  readonly target: WorkerTarget;
  readonly language: string;
  /** How far from the start this run may transcribe: the plan's length limit, or what the credits cover. */
  readonly maxSeconds: number;
  /** Which of the two `maxSeconds` is. Stored on a partial transcript. "length" when left out. */
  readonly limitedBy?: PartialLimit;
  /** Set when the run continues a partial transcript: only the difference is charged. */
  readonly previous?: PreviousTranscript;
  /** The target may be another recording than `previous` came from, so all of it is transcribed again. */
  readonly fromStart?: boolean;
  /** Ends this run's credit hold exactly once: the credits it costs, or 0 when the job failed (PRD 20.5). Returns the credits really charged. */
  readonly settle: (creditsCharged: number) => Promise<number>;
  /** Runs once when the job leaves the runner, whatever the outcome (deletes upload temp dirs). */
  readonly cleanup?: () => Promise<void>;
  /** Rewrites a finished transcript before it is stored and billed (the relay restores the link's metadata). */
  readonly adjustResult?: (transcript: WorkerTranscript) => WorkerTranscript;
}

/**
 * Takes over a failed run instead of finishing it. Returning true means the job stays `running` and
 * the taker now owns its `settle` and `cleanup`: it must end the job with `JobRunner.fail` or a new
 * `submit` that carries the same `settle`. Returning false finishes the job as if no taker existed.
 */
export type FailureHandoff = (job: Job, source: JobSource, code: WorkerErrorCode, reason: string | undefined) => boolean;

export interface JobRunnerOptions {
  readonly store: JobStore;
  readonly worker: MediaWorker;
  readonly concurrency: number;
  /** Credits a finished transcript costs, for a run that could go to `maxSeconds`. */
  readonly creditsFor: (transcript: WorkerTranscript, maxSeconds: number) => number;
  /** Counts a terminal outcome. Not awaited, and a failure here never changes the job. */
  readonly recordOutcome?: (job: Job, outcome: JobOutcome) => Promise<void>;
  /** Optional taker for failed runs (the home relay). Unset means every failure finishes the job. */
  readonly handoff?: FailureHandoff;
}

interface QueuedRun {
  readonly job: Job;
  readonly source: JobSource;
}

type Outcome =
  | { readonly ok: true; readonly transcript: WorkerTranscript; readonly credits: number }
  | { readonly ok: false; readonly code: WorkerErrorCode; readonly reason?: string | undefined };

/** Runs transcription jobs with at most `concurrency` worker processes at once. FIFO. */
export class JobRunner {
  private readonly queue: QueuedRun[] = [];
  private running = 0;
  /** Jobs being ended right now: stored as finished, but perhaps not charged yet. */
  private readonly finishing = new Map<string, Promise<void>>();
  /** The latest run submitted for each job that has not ended yet: waiting, running, or handed off. */
  private readonly owned = new Map<string, JobSource>();

  constructor(private readonly options: JobRunnerOptions) {
    if (!Number.isInteger(options.concurrency) || options.concurrency < 1) {
      throw new RangeError(`Job concurrency must be a positive integer, got ${options.concurrency}`);
    }
  }

  get runningCount(): number {
    return this.running;
  }

  get queuedCount(): number {
    return this.queue.length;
  }

  /** True from `submit` until the job's run has ended and is charged, also while a taker has it. */
  owns(jobId: string): boolean {
    return this.owned.has(jobId);
  }

  get ownedIds(): string[] {
    return [...this.owned.keys()];
  }

  submit(job: Job, source: JobSource): void {
    this.owned.set(job.id, source);
    this.queue.push({ job, source });
    this.drain();
  }

  private drain(): void {
    while (this.running < this.options.concurrency && this.queue.length > 0) {
      const next = this.queue.shift();
      if (next === undefined) return;
      this.running += 1;
      void this.execute(next).finally(() => {
        this.running -= 1;
        this.drain();
      });
    }
  }

  private async execute({ job, source }: QueuedRun): Promise<void> {
    try {
      await this.options.store.update(job.id, { status: "running", failure: null });
    } catch {
      // Store failure: the job stays non-terminal until it expires. Logged without details.
      logEvent("job.store_error", { job_id: job.id });
      await this.restore(job, source);
      await this.settle(job, source, 0);
      await this.cleanup(job, source);
      this.disown(job, source);
      return;
    }
    const outcome = await this.attempt(source);
    if (!outcome.ok && this.options.handoff?.(job, source, outcome.code, outcome.reason) === true) return;
    await this.finish(job, source, outcome);
  }

  /** Ends a handed-off job that could not be completed: failed with `code`, nothing charged. */
  fail(job: Job, source: JobSource, code: WorkerErrorCode, reason?: string): Promise<void> {
    return this.finish(job, source, { ok: false, code, reason });
  }

  /**
   * Resolves once a job that has just finished is charged too. The job is readable a moment before its hold
   * settles, and a caller who works out credits in that moment would count them as unspent.
   */
  whenSettled(jobId: string): Promise<void> {
    return this.finishing.get(jobId) ?? Promise.resolve();
  }

  private finish(job: Job, source: JobSource, outcome: Outcome): Promise<void> {
    const done = this.conclude(job, source, outcome).finally(() => {
      if (this.finishing.get(job.id) === done) this.finishing.delete(job.id);
      this.disown(job, source);
    });
    this.finishing.set(job.id, done);
    return done;
  }

  /** A failed job can be submitted again, with an upload, before its first run has settled: that run stays. */
  private disown(job: Job, source: JobSource): void {
    if (this.owned.get(job.id) === source) this.owned.delete(job.id);
  }

  private async conclude(job: Job, source: JobSource, outcome: Outcome): Promise<void> {
    const ending = endingOf(outcome, source.previous);
    let charged = 0;
    try {
      await this.options.store.update(job.id, ending.patch);
      charged = ending.charge;
      logEvent(outcome.ok ? "job.succeeded" : "job.failed", outcome.ok ? { job_id: job.id, method: outcome.transcript.method } : { job_id: job.id, code: outcome.code, ...(outcome.reason === undefined ? {} : { reason: outcome.reason }) });
      this.recordOutcome(job, outcome.ok ? "succeeded" : outcome.code);
    } catch {
      // Store failure: the job stays non-terminal until it expires. Logged without details.
      logEvent("job.store_error", { job_id: job.id });
      await this.restore(job, source);
    } finally {
      const paid = await this.settle(job, source, charged);
      if (paid < charged) await this.recordPaid(job, (source.previous?.creditsCharged ?? 0) + paid);
      await this.cleanup(job, source);
    }
  }

  /** Overlapping runs can cost more than was left. The job keeps what was paid, so continuing it later charges the rest. */
  private async recordPaid(job: Job, creditsCharged: number): Promise<void> {
    await this.options.store.update(job.id, { creditsCharged }).catch(() => logEvent("job.store_error", { job_id: job.id }));
  }

  /** Puts a continued job back to the transcript it had, after the store refused a write. */
  private async restore(job: Job, source: JobSource): Promise<void> {
    if (source.previous === undefined) return;
    for (let attempt = 1; attempt <= RESTORE_ATTEMPTS; attempt += 1) {
      try {
        await this.options.store.update(job.id, restoredPatch(source.previous));
        return;
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 100 * attempt));
      }
    }
    // The transcript is still on the row: the store brings it back when the active-job time is over.
    logEvent("job.restore_failed", { job_id: job.id });
  }

  /** Fire and forget: the counter is a report, so it neither delays nor fails the job. */
  private recordOutcome(job: Job, outcome: JobOutcome): void {
    const record = this.options.recordOutcome;
    if (record === undefined) return;
    void Promise.resolve()
      .then(() => record(job, outcome))
      .catch(() => logEvent("job.outcome_record_failed", { job_id: job.id }));
  }

  private async attempt(source: JobSource): Promise<Outcome> {
    try {
      const raw = await this.options.worker.transcribe({
        target: source.target,
        language: source.language,
        maxSeconds: source.maxSeconds,
        ...(source.previous === undefined || source.fromStart === true ? {} : { previous: source.previous.result }),
      });
      const transcript = withRunLimit(source.adjustResult === undefined ? raw : source.adjustResult(raw), source);
      return { ok: true, transcript, credits: this.options.creditsFor(transcript, source.maxSeconds) };
    } catch (error) {
      return error instanceof MediaWorkerError ? { ok: false, code: error.code, reason: error.reason } : { ok: false, code: "worker_failed" };
    }
  }

  /** Settlement is idempotent upstream, so a transient ledger error is retried before giving up. Returns the credits charged. */
  private async settle(job: Job, source: JobSource, creditsCharged: number): Promise<number> {
    for (let attempt = 1; attempt <= SETTLE_ATTEMPTS; attempt += 1) {
      try {
        return await source.settle(creditsCharged);
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 100 * attempt));
      }
    }
    logEvent("job.settle_failed", { job_id: job.id });
    return 0;
  }

  private async cleanup(job: Job, source: JobSource): Promise<void> {
    if (source.cleanup === undefined) return;
    await source.cleanup().catch(() => logEvent("job.cleanup_failed", { job_id: job.id }));
  }
}

/** A partial transcript also stores what limited its run. A complete one is stored as the worker gave it. */
function withRunLimit(transcript: WorkerTranscript, source: JobSource): WorkerTranscript {
  if (typeof transcript.transcribed_seconds !== "number") return transcript;
  return { ...transcript, limited_by: source.limitedBy ?? "length", limit_seconds: source.maxSeconds };
}

interface Ending {
  readonly patch: JobPatch;
  /** Credits this run is charged. */
  readonly charge: number;
}

function endingOf(outcome: Outcome, previous: PreviousTranscript | undefined): Ending {
  if (previous === undefined) {
    return outcome.ok
      ? { patch: { status: "succeeded", result: outcome.transcript, creditsCharged: outcome.credits }, charge: outcome.credits }
      : { patch: { status: "failed", failure: outcome.code }, charge: 0 };
  }
  if (!outcome.ok || !replacesPartial(outcome.transcript, previous.result)) {
    return { patch: restoredPatch(previous), charge: 0 };
  }
  const total = Math.max(previous.creditsCharged, outcome.credits);
  return {
    patch: { status: "succeeded", result: outcome.transcript, failure: null, creditsCharged: total },
    charge: total - previous.creditsCharged,
  };
}

function restoredPatch(previous: PreviousTranscript): JobPatch {
  return { status: "succeeded", result: previous.result, failure: null, creditsCharged: previous.creditsCharged };
}
