import { logEvent } from "../log.js";
import { MediaWorkerError } from "../worker/errors.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";
import type { MediaWorker, WorkerErrorCode, WorkerTarget } from "../worker/types.js";
import type { JobOutcome } from "./job-outcomes.js";
import type { JobStore } from "./job-store.js";
import type { Job, JobPatch } from "./types.js";

const SETTLE_ATTEMPTS = 3;

export interface JobSource {
  readonly target: WorkerTarget;
  readonly language: string;
  /** Longest media this run may process (the plan's limit, PRD 20.2). */
  readonly maxSeconds: number;
  /** Ends this run's credit hold exactly once: the credits charged, or 0 when the job failed (PRD 20.5). */
  readonly settle: (creditsCharged: number) => Promise<void>;
  /** Runs once when the job leaves the runner, whatever the outcome (deletes upload temp dirs). */
  readonly cleanup?: () => Promise<void>;
}

export interface JobRunnerOptions {
  readonly store: JobStore;
  readonly worker: MediaWorker;
  readonly concurrency: number;
  /** Credits a finished transcript costs. */
  readonly creditsFor: (transcript: WorkerTranscript) => number;
  /** Counts a terminal outcome. Not awaited, and a failure here never changes the job. */
  readonly recordOutcome?: (job: Job, outcome: JobOutcome) => Promise<void>;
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

  submit(job: Job, source: JobSource): void {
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
    let charged = 0;
    try {
      await this.options.store.update(job.id, { status: "running", failure: null });
      const outcome = await this.attempt(source);
      await this.options.store.update(job.id, terminalPatch(outcome));
      charged = outcome.ok ? outcome.credits : 0;
      logEvent(outcome.ok ? "job.succeeded" : "job.failed", outcome.ok ? { job_id: job.id, method: outcome.transcript.method } : { job_id: job.id, code: outcome.code, ...(outcome.reason === undefined ? {} : { reason: outcome.reason }) });
      this.recordOutcome(job, outcome.ok ? "succeeded" : outcome.code);
    } catch {
      // Store failure: the job stays non-terminal until it expires. Logged without details.
      logEvent("job.store_error", { job_id: job.id });
    } finally {
      await this.settle(job, source, charged);
      await this.cleanup(job, source);
    }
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
      const transcript = await this.options.worker.transcribe({
        target: source.target,
        language: source.language,
        maxSeconds: source.maxSeconds,
      });
      return { ok: true, transcript, credits: this.options.creditsFor(transcript) };
    } catch (error) {
      return error instanceof MediaWorkerError ? { ok: false, code: error.code, reason: error.reason } : { ok: false, code: "worker_failed" };
    }
  }

  /** Settlement is idempotent upstream, so a transient ledger error is retried before giving up. */
  private async settle(job: Job, source: JobSource, creditsCharged: number): Promise<void> {
    for (let attempt = 1; attempt <= SETTLE_ATTEMPTS; attempt += 1) {
      try {
        await source.settle(creditsCharged);
        return;
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 100 * attempt));
      }
    }
    logEvent("job.settle_failed", { job_id: job.id });
  }

  private async cleanup(job: Job, source: JobSource): Promise<void> {
    if (source.cleanup === undefined) return;
    await source.cleanup().catch(() => logEvent("job.cleanup_failed", { job_id: job.id }));
  }
}

function terminalPatch(outcome: Outcome): JobPatch {
  return outcome.ok
    ? { status: "succeeded", result: outcome.transcript, creditsCharged: outcome.credits }
    : { status: "failed", failure: outcome.code };
}
