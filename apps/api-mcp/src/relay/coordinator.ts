import type { RelayConfig } from "../config.js";
import { logEvent } from "../log.js";
import type { JobRunner, JobSource } from "../jobs/job-runner.js";
import type { Job } from "../jobs/types.js";
import { LENGTH_TOLERANCE_SECONDS } from "../quota/run-limit.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";
import type { WorkerErrorCode } from "../worker/types.js";

/** The relay counts as online while it is long-polling, or when it last called within this time. */
export const RELAY_ONLINE_MS = 30_000;
const HOUR_MS = 60 * 60 * 1000;

/** What GET /v1/relay/next hands the relay. */
export interface RelayAssignment {
  readonly job_id: string;
  readonly url: string;
  readonly language: string;
  readonly max_seconds: number;
}

/** Untrusted text the relay sends with the audio. Already cleaned and length-capped. */
export interface RelayMetadata {
  readonly title: string | null;
  readonly author: string | null;
  readonly durationSeconds: number | null;
}

export interface RelayFile {
  readonly path: string;
  readonly cleanup: () => Promise<void>;
}

interface Handoff {
  readonly job: Job;
  readonly source: JobSource;
  readonly url: string;
  /** The server's own failure, reported if the relay does not finish the job. */
  readonly code: WorkerErrorCode;
  readonly reason: string | undefined;
  claimed: boolean;
  /** Epoch ms after which the handoff falls back to the server's own failure. */
  deadline: number;
  timer: NodeJS.Timeout | undefined;
}

type Waiter = (assignment: RelayAssignment | undefined) => void;

export interface RelayCoordinatorOptions {
  readonly config: RelayConfig;
  readonly runner: JobRunner;
  readonly now: () => number;
}

/**
 * Hands link jobs the host refused (`blocked_bot_check`, or `retrieval_failed` with HTTP 429) to the operator's home relay, one job at a time.
 *
 * A handed-off job stays `running` and keeps its original credit hold. From the handoff on, this
 * class owns that hold's `settle` and the source's `cleanup`: a result goes back through the runner
 * with the same `settle` (one hold, one charge), and every other ending calls `runner.fail`, which
 * settles to 0. When the relay is off, offline, busy or over its hourly cap, `offer` returns false and
 * the runner finishes the job exactly as before. State is in memory: if the API restarts mid-relay,
 * the job is left to the active-job TTL and the stale-hold release in `runMaintenance`.
 */
export class RelayCoordinator {
  private current: Handoff | undefined;
  private waiters: Waiter[] = [];
  private lastSeenAt: number | undefined;
  private offers: number[] = [];
  private closed = false;

  constructor(private readonly options: RelayCoordinatorOptions) {}

  /** Long polls waiting right now (0 or 1 with one relay). */
  get waitingPolls(): number {
    return this.waiters.length;
  }

  get enabled(): boolean {
    return this.options.config.token !== undefined;
  }

  /** The runner's FailureHandoff. True when the relay took the job. */
  offer(job: Job, source: JobSource, code: WorkerErrorCode, reason: string | undefined): boolean {
    if (!relayable(code, reason) || source.target.kind !== "url") return false;
    if (!this.enabled || this.closed || !this.online() || this.current !== undefined) return false;
    const now = this.options.now();
    this.offers = this.offers.filter((at) => at > now - HOUR_MS);
    if (this.offers.length >= this.options.config.maxPerHour) {
      logEvent("relay.capped", { job_id: job.id });
      return false;
    }
    this.offers.push(now);
    const handoff: Handoff = { job, source, url: source.target.url, code, reason, claimed: false, deadline: 0, timer: undefined };
    this.current = handoff;
    logEvent("relay.offered", { job_id: job.id });
    this.arm(handoff, this.options.config.claimTimeoutMs);
    const waiter = this.waiters.shift();
    if (waiter !== undefined) waiter(this.claim(handoff));
    return true;
  }

  /**
   * GET /v1/relay/next. Resolves with the waiting job (now claimed), or undefined after the poll wait.
   * `onAbandon` is called with a cancel function the route runs when the connection closes early.
   */
  async next(onAbandon: (cancel: () => void) => void): Promise<RelayAssignment | undefined> {
    this.touch();
    const waiting = this.current;
    if (waiting !== undefined && !waiting.claimed) return this.claim(waiting);
    if (this.closed) return undefined;
    const assignment = await new Promise<RelayAssignment | undefined>((resolve) => {
      const waiter: Waiter = (value) => {
        clearTimeout(timer);
        resolve(value);
      };
      const remove = (): void => {
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) this.waiters.splice(index, 1);
      };
      const timer = setTimeout(() => {
        remove();
        resolve(undefined);
      }, this.options.config.pollWaitMs);
      timer.unref();
      this.waiters.push(waiter);
      onAbandon(() => {
        remove();
        clearTimeout(timer);
        resolve(undefined);
      });
    });
    this.touch();
    return assignment;
  }

  /** True when this job is claimed by the relay and still waiting for its audio or failure. */
  isClaimed(jobId: string): boolean {
    this.touch();
    return this.current?.job.id === jobId && this.current.claimed;
  }

  /** The relay fetched the audio: run the worker on it under the job's original hold. */
  complete(jobId: string, file: RelayFile, metadata: RelayMetadata): boolean {
    const handoff = this.take(jobId);
    if (handoff === undefined) return false;
    logEvent("relay.succeeded", { job_id: jobId });
    const original = handoff.source;
    this.options.runner.submit(handoff.job, {
      // The hold, the limit, and the partial transcript a continued run started from all stay the same.
      ...original,
      target: { kind: "file", path: file.path },
      fromStart: !sameLength(original.previous?.result.source.duration_seconds, metadata.durationSeconds),
      cleanup: async () => {
        await file.cleanup();
        if (original.cleanup !== undefined) await original.cleanup();
      },
      adjustResult: (transcript) => withLinkMetadata(transcript, metadata, original.maxSeconds),
    });
    return true;
  }

  /** The relay could not fetch the link either: the job fails with the relay's code. */
  async fail(jobId: string, code: WorkerErrorCode, reason: string): Promise<boolean> {
    const handoff = this.take(jobId);
    if (handoff === undefined) return false;
    logEvent("relay.failed", { job_id: jobId, code, reason });
    // An older relay refuses a link longer than `max_seconds`. When credits set that limit, "too long for one
    // transcription" would be wrong, so the job ends with the server's own failure and its upload link.
    if (code === "too_long" && handoff.source.limitedBy === "credits") {
      await this.options.runner.fail(handoff.job, handoff.source, handoff.code, handoff.reason);
      return true;
    }
    await this.options.runner.fail(handoff.job, handoff.source, code, reason);
    return true;
  }

  /** Maintenance check, in case a timer did not fire: ends a handoff past its deadline. */
  async sweep(): Promise<void> {
    const handoff = this.current;
    if (handoff !== undefined && this.options.now() >= handoff.deadline) await this.expire(handoff);
  }

  /** Stops waiting polls and timers. A handoff in flight is left to the active-job TTL, like a restart. */
  close(): void {
    this.closed = true;
    for (const waiter of this.waiters.splice(0)) waiter(undefined);
    if (this.current?.timer !== undefined) clearTimeout(this.current.timer);
  }

  private online(): boolean {
    if (this.waiters.length > 0) return true;
    return this.lastSeenAt !== undefined && this.options.now() - this.lastSeenAt <= RELAY_ONLINE_MS;
  }

  private touch(): void {
    this.lastSeenAt = this.options.now();
  }

  private claim(handoff: Handoff): RelayAssignment {
    handoff.claimed = true;
    logEvent("relay.claimed", { job_id: handoff.job.id });
    this.arm(handoff, this.options.config.resultTimeoutMs);
    return { job_id: handoff.job.id, url: handoff.url, language: handoff.source.language, max_seconds: handoff.source.maxSeconds };
  }

  private arm(handoff: Handoff, ms: number): void {
    if (handoff.timer !== undefined) clearTimeout(handoff.timer);
    handoff.deadline = this.options.now() + ms;
    handoff.timer = setTimeout(() => void this.expire(handoff), ms);
    handoff.timer.unref();
  }

  private take(jobId: string): Handoff | undefined {
    this.touch();
    const handoff = this.current;
    if (handoff === undefined || handoff.job.id !== jobId || !handoff.claimed) return undefined;
    this.release(handoff);
    return handoff;
  }

  private release(handoff: Handoff): void {
    if (handoff.timer !== undefined) clearTimeout(handoff.timer);
    if (this.current === handoff) this.current = undefined;
  }

  private async expire(handoff: Handoff): Promise<void> {
    if (this.current !== handoff) return;
    this.release(handoff);
    logEvent("relay.timeout", { job_id: handoff.job.id, phase: handoff.claimed ? "result" : "claim" });
    await this.options.runner.fail(handoff.job, handoff.source, handoff.code, handoff.reason);
  }
}

/**
 * Failures where the host refused this server rather than the video: its automated-access check, or an
 * HTTP 429 that outlasted the worker's own retry. A home connection is likely to get through.
 */
export function relayable(code: WorkerErrorCode, reason: string | undefined): boolean {
  return code === "blocked_bot_check" || (code === "retrieval_failed" && reason === "http_429");
}

/** The worker read a file, so its metadata names the file. Put back what the link had. */
function withLinkMetadata(transcript: WorkerTranscript, metadata: RelayMetadata, maxSeconds: number): WorkerTranscript {
  return {
    ...transcript,
    source: {
      platform: "public",
      content_type: "video",
      title: metadata.title,
      author: metadata.author,
      duration_seconds: linkDuration(transcript, metadata.durationSeconds, maxSeconds),
    },
  };
}

/**
 * Whether the link still has the length it had when a partial transcript was made. If not, it was edited or carries
 * other advertisements, and the earlier times no longer fit. The worker checks links itself, but not files.
 */
function sameLength(before: number | null | undefined, now: number | null): boolean {
  return typeof before === "number" && now !== null && Math.abs(before - now) <= LENGTH_TOLERANCE_SECONDS;
}

/**
 * The relay cuts a long recording a little past the run's limit, so for a partial transcript the longer of the
 * two lengths is the link's own. A complete transcript is billed by its length: that is the probed one, and the
 * relay's figure only fills a gap. A figure over the run's limit cannot belong to a file read to its end.
 */
function linkDuration(transcript: WorkerTranscript, declared: number | null, maxSeconds: number): number | null {
  const probed = transcript.source.duration_seconds ?? null;
  if (typeof transcript.transcribed_seconds === "number") return declared === null ? probed : Math.max(declared, probed ?? 0);
  if (probed !== null || declared === null) return probed;
  return declared <= maxSeconds + LENGTH_TOLERANCE_SECONDS ? declared : null;
}
