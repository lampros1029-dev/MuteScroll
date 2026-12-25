import { jobClientFrom } from "./client.js";
import { LiveJobConflictError, type CreateOrReuseResult, type JobClientFact, type JobStore, type PageRequest } from "./job-store.js";
import { ttlMsFor } from "./ttl.js";
import type { Job, JobPatch, JobSummary, JobTtls, NewJob } from "./types.js";

export interface MemoryJobStoreOptions {
  readonly ttl: JobTtls;
  readonly now: () => number;
}

export class MemoryJobStore implements JobStore {
  private readonly jobs = new Map<string, Job>();
  /** One live job per dedupe key (queued, running or succeeded). */
  private readonly keyIndex = new Map<string, string>();

  constructor(private readonly options: MemoryJobStoreOptions) {}

  async createOrReuse(input: NewJob): Promise<CreateOrReuseResult> {
    // No await between the lookup and the insert: the check and the write are one step.
    const existingId = this.keyIndex.get(input.key);
    const existing = existingId === undefined ? undefined : this.live(existingId);
    if (existing !== undefined && existing.status !== "failed") return { job: { ...existing }, created: false };
    const now = this.options.now();
    const job: Job = {
      id: input.id,
      key: input.key,
      status: "queued",
      language: input.language,
      platform: input.platform,
      ownerUserId: input.ownerUserId,
      teamOwnerId: input.teamOwnerId ?? null,
      result: null,
      failure: null,
      creditsCharged: 0,
      createdAt: now,
      updatedAt: now,
      expiresAt: now + this.options.ttl.activeMs,
      client: jobClientFrom(input.client),
    };
    this.jobs.set(job.id, job);
    this.indexIfFree(job);
    return { job: { ...job }, created: true };
  }

  async get(id: string): Promise<Job | undefined> {
    const job = this.live(id);
    return job === undefined ? undefined : { ...job };
  }

  async update(id: string, patch: JobPatch): Promise<Job | undefined> {
    const current = this.live(id);
    return current === undefined ? undefined : this.write(current, patch);
  }

  async requeueFailed(id: string): Promise<Job | undefined> {
    const current = this.live(id);
    if (current === undefined || current.status !== "failed") return undefined;
    const holder = this.keyIndex.get(current.key);
    if (holder !== undefined && holder !== id && this.live(holder) !== undefined) throw new LiveJobConflictError();
    return this.write(current, { status: "queued", failure: null });
  }

  async requeuePartial(id: string, seenSeconds?: number): Promise<Job | undefined> {
    // No await between the check and the write: of two calls only the first sees a succeeded job.
    const current = this.live(id);
    const transcribed = current?.result?.transcribed_seconds;
    if (current === undefined || current.status !== "succeeded" || typeof transcribed !== "number") return undefined;
    if (seenSeconds !== undefined && seenSeconds !== transcribed) return undefined;
    return this.write(current, { status: "queued", failure: null });
  }

  async findReusable(key: string): Promise<Job | undefined> {
    const id = this.keyIndex.get(key);
    if (id === undefined) return undefined;
    const job = this.live(id);
    if (job === undefined || job.status === "failed") {
      this.keyIndex.delete(key);
      return undefined;
    }
    return { ...job };
  }

  async listForUser(userId: string, page: PageRequest, teamOwnerId: string | null = null): Promise<JobSummary[]> {
    return [...this.jobs.values()]
      .filter((job) => job.ownerUserId === userId || (teamOwnerId !== null && job.teamOwnerId === teamOwnerId))
      .map((job) => this.live(job.id))
      .filter((job): job is Job => job !== undefined)
      // Newest first; equal times fall back to id, as the Postgres ORDER BY does.
      .sort((a, b) => b.createdAt - a.createdAt || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0))
      .slice(page.offset, page.offset + page.limit)
      .map((job) => ({
        id: job.id,
        status: job.status,
        platform: job.platform,
        title: job.result?.source.title ?? null,
        createdAt: job.createdAt,
      }));
  }

  async removeFinished(id: string): Promise<boolean> {
    const job = this.live(id);
    if (job === undefined || job.status === "queued" || job.status === "running") return false;
    this.remove(job);
    return true;
  }

  async removeForUser(userId: string): Promise<void> {
    for (const job of [...this.jobs.values()]) {
      if (job.ownerUserId === userId) this.remove(job);
    }
  }

  async listClientFacts(): Promise<JobClientFact[]> {
    const groups = new Map<string, JobClientFact>();
    for (const job of this.jobs.values()) {
      const day = new Date(job.createdAt).toISOString().slice(0, 10);
      const key = JSON.stringify([day, job.client]);
      const existing = groups.get(key);
      if (existing === undefined) groups.set(key, { day, client: job.client, count: 1 });
      else groups.set(key, { day, client: existing.client, count: existing.count + 1 });
    }
    return [...groups.values()].sort((a, b) => a.day.localeCompare(b.day) || a.count - b.count);
  }

  async pruneExpired(owned: readonly string[] = []): Promise<number> {
    for (const id of owned) {
      const job = this.jobs.get(id);
      if (job !== undefined && isActive(job)) this.jobs.set(id, { ...job, expiresAt: this.options.now() + this.options.ttl.activeMs });
    }
    let removed = 0;
    for (const id of [...this.jobs.keys()]) if (this.live(id) === undefined) removed += 1;
    return removed;
  }

  private write(current: Job, patch: JobPatch): Job {
    const now = this.options.now();
    const status = patch.status ?? current.status;
    const next: Job = {
      ...current,
      status,
      result: patch.result !== undefined ? patch.result : current.result,
      failure: patch.failure !== undefined ? patch.failure : current.failure,
      creditsCharged: patch.creditsCharged ?? current.creditsCharged,
      updatedAt: now,
      expiresAt: now + ttlMsFor(status, current.ownerUserId, this.options.ttl),
    };
    this.jobs.set(next.id, next);
    this.syncIndex(next);
    return { ...next };
  }

  private live(id: string): Job | undefined {
    const job = this.jobs.get(id);
    if (job === undefined) return undefined;
    if (job.expiresAt > this.options.now()) return job;
    // A partial transcript whose continued run never ended goes back to what it was.
    if (isActive(job) && typeof job.result?.transcribed_seconds === "number") return this.write(job, { status: "succeeded", failure: null });
    this.remove(job);
    return undefined;
  }

  private indexIfFree(job: Job): void {
    if (job.status === "failed") return;
    const holder = this.keyIndex.get(job.key);
    // A holder that has expired no longer blocks the key.
    if (holder !== undefined && holder !== job.id && this.live(holder) !== undefined) return;
    this.keyIndex.set(job.key, job.id);
  }

  private syncIndex(job: Job): void {
    if (job.status === "failed") {
      if (this.keyIndex.get(job.key) === job.id) this.keyIndex.delete(job.key);
      return;
    }
    this.indexIfFree(job);
  }

  private remove(job: Job): void {
    this.jobs.delete(job.id);
    if (this.keyIndex.get(job.key) === job.id) this.keyIndex.delete(job.key);
  }
}

function isActive(job: Job): boolean {
  return job.status === "queued" || job.status === "running";
}
