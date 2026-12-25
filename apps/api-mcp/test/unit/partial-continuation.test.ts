import { describe, expect, it } from "vitest";

import { Billing } from "../../src/billing/billing.js";
import { periodKey } from "../../src/billing/period.js";
import { planDefinition, type PlanId } from "../../src/billing/plans.js";
import type { Caller } from "../../src/caller.js";
import { JobRunner } from "../../src/jobs/job-runner.js";
import { TranscriptionService, type RequestOutcome } from "../../src/jobs/transcription-service.js";
import type { Job } from "../../src/jobs/types.js";
import { CreditQuota } from "../../src/quota/credit-quota.js";
import { billableSeconds } from "../../src/quota/run-limit.js";
import { createMemoryStores, type Stores } from "../../src/stores.js";
import { UploadTokenStore } from "../../src/upload/tokens.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import { delay, FakeWorker, recordingOf, type WorkerBehaviour } from "../helpers/fake-worker.js";
import { partialFixture } from "../helpers/fixtures.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { creditsForDuration } from "@mutescroll/shared";

const NOW = Date.UTC(2026, 9, 15, 12);
const URL_A = "https://example.com/video/long";
const TTL = { activeMs: 3_600_000, succeededMs: 86_400_000, accountSucceededMs: 604_800_000, failedMs: 3_600_000 };
type Account = Extract<Caller, { kind: "account" }>;

function build(behaviour: WorkerBehaviour, now: () => number = () => NOW, stores: Stores = createMemoryStores({ ttl: TTL, now }), concurrency = 2) {
  const worker = new FakeWorker(behaviour);
  const quota = new CreditQuota({ allowance: 5, windowMs: 86_400_000, now });
  const billing = new Billing({ quota, ledger: stores.ledger, now });
  const runner = new JobRunner({ store: stores.jobs, worker, concurrency, creditsFor: (t, max) => creditsForDuration(billableSeconds(t, max)) });
  const service = new TranscriptionService({
    store: stores.jobs,
    runner,
    billing,
    users: stores.users,
    uploads: new UploadTokenStore({ ttlMs: 3_600_000, now }),
    now: Date.now,
    sleep: (ms) => delay(ms, undefined),
    mediaMaxSeconds: 10_800,
  });

  /** An account with exactly `credits` left this month. */
  async function account(plan: PlanId, credits: number, id = "usr_1"): Promise<Account> {
    await stores.users.create({ id, email: `${id}@example.test`, passwordHash: "x", plan, createdAt: NOW });
    const allowance = planDefinition(plan).monthlyCredits;
    const spent = allowance - credits;
    if (spent > 0) await stores.ledger.reserve({ userId: id, jobId: "x", runKey: `spent_${id}`, period: periodKey(NOW), credits: spent, allowance, now: NOW });
    return { kind: "account", userId: id, plan, operator: false, unlimited: false };
  }
  async function idle(): Promise<void> {
    while (runner.runningCount > 0 || runner.queuedCount > 0) await delay(2, undefined);
  }
  const ask = (caller: Caller, url = URL_A): Promise<RequestOutcome> => service.request({ canonicalUrl: url, platform: "public", language: "auto", caller });
  /** Asks, waits for the run to end and be charged, and returns the stored job. */
  async function run(caller: Caller): Promise<Job> {
    const outcome = await ask(caller);
    if (outcome.kind !== "job") throw new Error(outcome.kind);
    await idle();
    const job = await stores.jobs.get(outcome.job.id);
    if (job === undefined) throw new Error("job missing");
    return job;
  }
  return { stores, worker, billing, quota, runner, service, account, idle, ask, run };
}

describe("the limit of one run", () => {
  it("stops at the credits that are left, when they cover less than the plan's length", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("creator", 3);
    const job = await f.run(caller);
    expect(f.worker.requests[0]?.maxSeconds).toBe(1800);
    expect(job).toMatchObject({ status: "succeeded", creditsCharged: 3, result: { transcribed_seconds: 1800, limited_by: "credits" } });
    expect(await f.billing.remaining(caller)).toBe(0);
  });

  it("stops at the plan's length when the credits cover it", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("creator", 6);
    expect(await f.run(caller)).toMatchObject({ creditsCharged: 6, result: { transcribed_seconds: 3600, limited_by: "length" } });
  });

  it("does not limit an unlimited account by credits", async () => {
    const f = build(recordingOf(8043));
    const caller = { ...(await f.account("pro", 0)), unlimited: true };
    expect(await f.run(caller)).toMatchObject({ status: "succeeded", creditsCharged: 14, result: { transcribed_seconds: null } });
  });

  it("still refuses a new link at zero credits", async () => {
    const f = build(recordingOf(8043));
    expect((await f.ask(await f.account("creator", 0))).kind).toBe("quota_exceeded");
    expect(f.worker.requests).toHaveLength(0);
  });

  it("applies to uploaded files, and to a failed link continued by upload", async () => {
    const f = build(async (request, call) => {
      if (request.target.kind === "url") throw new MediaWorkerError("retrieval_failed");
      return recordingOf(8043)(request, call);
    });
    const caller = await f.account("creator", 2);
    const failed = await f.run(caller);
    expect(await f.service.continueFailedJob(failed.id, { path: "/tmp/a.mp4", cleanup: async () => undefined }, "ip")).toBe("accepted");
    await f.idle();
    expect(f.worker.requests[1]?.maxSeconds).toBe(1200);
    expect(await f.stores.jobs.get(failed.id)).toMatchObject({ status: "succeeded", creditsCharged: 2, result: { limited_by: "credits" } });

    const other = await f.account("creator", 1, "usr_2");
    await f.service.startFileJob(other, { path: "/tmp/b.mp4", cleanup: async () => undefined });
    await f.idle();
    expect(f.worker.requests[2]?.maxSeconds).toBe(600);
  });
});

describe("continuing a partial", () => {
  /** A Free account's ten-minute partial, then the same account on a longer plan. */
  async function upgraded(behaviour: WorkerBehaviour, credits: number) {
    const f = build(behaviour);
    const free = await f.account("free", 20);
    const first = await f.run(free);
    const plan = "creator" as const;
    const allowance = planDefinition(plan).monthlyCredits;
    await f.stores.ledger.reserve({ userId: free.userId, jobId: "x", runKey: "spent", period: periodKey(NOW), credits: allowance - 1 - credits, allowance, now: NOW });
    const caller: Account = { ...free, plan };
    expect(await f.billing.remaining(caller)).toBe(credits);
    return { ...f, free, caller, first };
  }

  it("runs the same job again and charges only the difference", async () => {
    const f = await upgraded(recordingOf(3000), 100);
    expect(f.first).toMatchObject({ creditsCharged: 1, result: { transcribed_seconds: 600, limited_by: "length" } });
    expect(await f.service.canContinue(f.first, f.caller)).toBe(true);
    const done = await f.run(f.caller);
    expect(done).toMatchObject({ id: f.first.id, status: "succeeded", creditsCharged: 5, result: { transcribed_seconds: null } });
    expect(f.worker.requests[1]?.maxSeconds).toBe(3600);
    expect(await f.billing.remaining(f.caller)).toBe(96);
    expect(await f.service.canContinue(done, f.caller)).toBe(false);
  });

  it("gives the worker the partial to go on from, and a new link nothing", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("free", 5);
    const first = await f.run(caller);
    await f.run({ ...caller, plan: "creator" });
    expect(f.worker.requests).toHaveLength(2);
    expect(f.worker.requests[0]?.previous).toBeUndefined();
    expect(f.worker.requests[1]?.previous).toEqual(first.result);
  });

  it("counts the credits already charged on the job towards the new limit", async () => {
    const f = await upgraded(recordingOf(8043), 2);
    expect(await f.run(f.caller)).toMatchObject({ creditsCharged: 3, result: { transcribed_seconds: 1800, limited_by: "credits" } });
    expect(await f.billing.remaining(f.caller)).toBe(0);
  });

  it("records what was really paid when overlapping runs share the last credits, and collects the rest on continuing", async () => {
    const f = build(recordingOf(3000, 20));
    const caller = await f.account("creator", 3);
    const urls = ["https://example.com/video/one", "https://example.com/video/two"];
    const both = async (who: Caller): Promise<number[]> => {
      const asked = await Promise.all(urls.map((url) => f.ask(who, url)));
      await f.idle();
      return Promise.all(asked.map(async (outcome) => (outcome.kind === "job" ? ((await f.stores.jobs.get(outcome.job.id))?.creditsCharged ?? 0) : 0)));
    };
    const first = await both(caller);
    expect(first[0]! + first[1]!).toBe(3);
    expect(await f.billing.remaining(caller)).toBe(0);

    await f.stores.users.addBonusCredits(caller.userId, 50);
    expect(await both(caller)).toEqual([5, 5]);
    expect(await f.billing.remaining(caller)).toBe(50 - 7);
  });

  it("returns the stored partial, runs nothing and holds nothing when the limit is the same", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("free", 20);
    const first = await f.run(caller);
    expect(await f.service.canContinue(first, caller)).toBe(false);
    const again = await f.run(caller);
    expect(again).toEqual(first);
    expect(f.worker.requests).toHaveLength(1);
    expect(await f.billing.remaining(caller)).toBe(19);
  });

  it("returns the stored partial at zero credits, never quota_exceeded", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("creator", 3);
    const first = await f.run(caller);
    expect(await f.ask(caller)).toMatchObject({ kind: "job", job: { id: first.id, status: "succeeded" } });
    expect(f.worker.requests).toHaveLength(1);
  });

  it("does not offer more in the moment between a finished run and its charge", async () => {
    const f = build(recordingOf(8043));
    const caller = await f.account("creator", 3);
    const settle = f.stores.ledger.settle.bind(f.stores.ledger);
    f.stores.ledger.settle = async (input) => {
      await delay(40, undefined);
      return settle(input);
    };
    const outcome = await f.ask(caller);
    if (outcome.kind !== "job") throw new Error("expected a job");
    const seen = await f.service.waitForSettled(outcome.job.id, 2000, 2);
    if (seen === undefined) throw new Error("job missing");
    expect(await f.service.canContinue(seen, caller)).toBe(false);
    await f.ask(caller);
    await f.idle();
    expect(f.worker.requests).toHaveLength(1);
  });

  it("starts one run for two simultaneous requests and gives the other hold back", async () => {
    const f = await upgraded(recordingOf(3000, 20), 100);
    const outcomes = await Promise.all([f.ask(f.caller), f.ask(f.caller)]);
    for (const outcome of outcomes) {
      expect(outcome).toMatchObject({ kind: "job", job: { id: f.first.id, status: expect.stringMatching(/^(queued|running)$/) } });
    }
    expect(await f.billing.remaining(f.caller)).toBe(99);
    await f.idle();
    expect(f.worker.requests).toHaveLength(2);
    expect(await f.billing.remaining(f.caller)).toBe(96);
  });

  it("keeps the partial and its charge when the new run fails", async () => {
    const f = await upgraded(async (request, call) => {
      if (call > 0) throw new MediaWorkerError("retrieval_failed");
      return recordingOf(3000)(request, call);
    }, 100);
    const after = await f.run(f.caller);
    expect(after).toMatchObject({ id: f.first.id, status: "succeeded", failure: null, creditsCharged: 1, result: f.first.result });
    expect(await f.billing.remaining(f.caller)).toBe(100);
    expect(await f.service.canContinue(after, f.caller)).toBe(true);
  });

  it("gives the hold back when the store refuses to queue the job again", async () => {
    const f = await upgraded(recordingOf(3000), 100);
    f.stores.jobs.requeuePartial = async () => Promise.reject(new Error("database gone"));
    await expect(f.ask(f.caller)).rejects.toThrow("database gone");
    expect(await f.billing.remaining(f.caller)).toBe(100);
  });

  it("lets an unlimited account continue", async () => {
    const f = await upgraded(recordingOf(3000), 0);
    expect(await f.service.canContinue(f.first, f.caller)).toBe(false);
    const unlimited = { ...f.caller, unlimited: true };
    expect(await f.service.canContinue(f.first, unlimited)).toBe(true);
    expect(await f.run(unlimited)).toMatchObject({ creditsCharged: 5, result: { transcribed_seconds: null } });
  });

  it("never continues an anonymous partial, and never one for someone in another scope", async () => {
    const f = build(recordingOf(8043));
    const anonymous: Caller = { kind: "anonymous", clientKey: "1.1.1.1" };
    const first = await f.run(anonymous);
    expect(first).toMatchObject({ creditsCharged: 1, result: { transcribed_seconds: 600 } });
    expect(await f.service.canContinue(first, anonymous)).toBe(false);
    // A signed-in viewer who holds the id would start their own job, not continue this one.
    expect(await f.service.canContinue(first, await f.account("pro", 100))).toBe(false);
    await f.run({ kind: "anonymous", clientKey: "2.2.2.2" });
    expect(f.worker.requests).toHaveLength(1);
  });

  it("never continues a transcript that came from an uploaded file, even under a link's key", async () => {
    const upload = { ...partialFixture(600, 8043), source: { platform: "upload", duration_seconds: 8043 } };
    const f = await upgraded(async () => upload, 100);
    expect(await f.service.canContinue(f.first, f.caller)).toBe(false);
    await f.run(f.caller);
    expect(f.worker.requests).toHaveLength(1);
  });

  it("lets a teammate continue the team's partial, paid by the owner", async () => {
    const f = build(recordingOf(3000));
    const owner = await f.account("team", 2, "usr_owner");
    const team = { plan: "team" as const, billingUserId: owner.userId, teamOwnerId: owner.userId };
    const maker: Account = { ...(await f.account("free", 20, "usr_maker")), ...team };
    const mate: Account = { ...(await f.account("free", 20, "usr_mate")), ...team };
    const first = await f.run(maker);
    expect(first).toMatchObject({ creditsCharged: 2, result: { transcribed_seconds: 1200, limited_by: "credits" } });
    expect(await f.service.canContinue(first, mate)).toBe(false);
    // Credits return next month; here the owner's pool is freed by releasing the earlier usage.
    await f.stores.ledger.settle({ userId: owner.userId, jobId: "x", runKey: "spent_usr_owner", period: periodKey(NOW), reserved: 100, charged: 0, now: NOW });
    expect(await f.service.canContinue(first, mate)).toBe(true);
    expect(await f.run(mate)).toMatchObject({ id: first.id, ownerUserId: "usr_maker", creditsCharged: 5 });
    expect(await f.billing.remaining(owner)).toBe(97);
    expect(await f.billing.remaining({ ...mate, plan: "free", billingUserId: mate.userId })).toBe(20);
  });
});

describe.each(STORE_MODES)("a continued run that outlasts the active-job time on $name stores", (mode) => {
  /** A 3600 s partial (6 credits) of an account that is now on Pro with 100 credits, and a clock to move. */
  async function partialOnPro(behaviour: WorkerBehaviour, concurrency = 2) {
    let clock = NOW;
    const now = () => clock;
    const fixture = await mode.open(TTL, now);
    const f = build(behaviour, now, fixture.stores, concurrency);
    const creator = await f.account("creator", 6);
    const first = await f.run(creator);
    expect(first).toMatchObject({ creditsCharged: 6, result: { transcribed_seconds: 3600 } });
    const caller: Account = { ...creator, plan: "pro" };
    return { ...f, fixture, caller, first, now, before: (await f.billing.remaining(caller)) ?? 0, pastActiveTime: () => void (clock += TTL.activeMs + 1) };
  }
  const never = new Promise<never>(() => undefined);

  it("gives the partial back to whoever asks first after the process died, and charges only the difference", async () => {
    const f = await partialOnPro((request, call) => (call === 0 ? recordingOf(8043)(request, call) : never));
    try {
      expect(await f.ask(f.caller)).toMatchObject({ kind: "job", job: { id: f.first.id, status: "queued" } });
      f.pastActiveTime();
      // A new process on the same database, before its first maintenance pass.
      const next = build(recordingOf(8043), f.now, f.fixture.stores);
      expect(await next.service.listLibrary(f.caller, { limit: 10, offset: 0 })).toMatchObject([{ id: f.first.id, status: "succeeded" }]);
      expect(await next.run(f.caller)).toMatchObject({ id: f.first.id, creditsCharged: 14, result: { transcribed_seconds: null } });
      // The dead run's 1-credit hold is still there; maintenance releases it.
      expect(await f.billing.remaining(f.caller)).toBe(f.before - 8 - 1);
    } finally {
      await f.fixture.close();
    }
  });

  it.each([
    ["succeeds", true, true],
    ["fails", false, true],
    ["succeeds, and maintenance is late", true, false],
    ["fails, and maintenance is late", false, false],
  ])("starts no second run while the first still waits in the queue, which then %s", async (_name, succeeds, maintained) => {
    let release = (): void => undefined;
    const blocked = new Promise<void>((resolve) => (release = resolve));
    const f = await partialOnPro(async (request, call) => {
      if (call === 1) await blocked;
      if (call === 2 && !succeeds) throw new MediaWorkerError("retrieval_failed");
      return recordingOf(8043)(request, call);
    }, 1);
    try {
      const other = await f.account("pro", 100, "usr_2");
      const slow = await f.ask(other, "https://example.com/video/slow");
      if (slow.kind !== "job") throw new Error("expected a job");
      await f.ask(f.caller);
      f.pastActiveTime();
      if (maintained) await f.service.pruneExpired();
      const stored = await f.service.get(f.first.id);
      expect(stored?.status).toBe(maintained ? "queued" : "succeeded");
      if (stored !== undefined) expect(await f.service.canContinue(stored, f.caller)).toBe(false);
      expect(await f.ask(f.caller)).toMatchObject({ kind: "job", job: { id: f.first.id } });
      expect(f.runner.queuedCount).toBe(1);

      release();
      await f.idle();
      expect(f.worker.requests).toHaveLength(3);
      if (maintained) expect(await f.service.get(slow.job.id)).toMatchObject({ status: "succeeded" });
      expect(await f.service.get(f.first.id)).toMatchObject({ status: "succeeded", creditsCharged: succeeds ? 14 : 6, result: { transcribed_seconds: succeeds ? null : 3600 } });
      expect(await f.billing.remaining(f.caller)).toBe(f.before - (succeeds ? 8 : 0));
      const after = await f.service.get(f.first.id);
      if (after !== undefined) expect(await f.service.canContinue(after, f.caller)).toBe(!succeeds);
    } finally {
      await f.fixture.close();
    }
  });
});
