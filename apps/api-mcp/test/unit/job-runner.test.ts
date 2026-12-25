import { describe, expect, it, vi } from "vitest";

import { JobRunner, type JobSource } from "../../src/jobs/job-runner.js";
import { MemoryJobStore } from "../../src/jobs/memory-job-store.js";
import type { Job, JobPatch } from "../../src/jobs/types.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import type { WorkerTranscript } from "../../src/worker/transcript-schema.js";
import type { MediaWorker, WorkerRequest } from "../../src/worker/types.js";
import { partialFixture, transcriptFixture } from "../helpers/fixtures.js";
import { delay } from "../helpers/fake-worker.js";

const TTL = { activeMs: 60_000, succeededMs: 60_000, accountSucceededMs: 60_000, failedMs: 60_000 };

interface Settlement {
  readonly id: string;
  readonly credits: number;
}

function setup(worker: MediaWorker, concurrency = 2, store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() })) {
  const settled: Settlement[] = [];
  const runner = new JobRunner({
    store,
    worker,
    concurrency,
    creditsFor: (t: WorkerTranscript) => Math.max(1, Math.ceil((t.source.duration_seconds ?? 0) / 600)),
  });
  return { store, runner, settled };
}

function sourceFor(settled: Settlement[], id: string, extra: Partial<JobSource> = {}): JobSource {
  return {
    target: { kind: "url", url: "https://example.com/video/sample" },
    language: "auto",
    maxSeconds: 3600,
    settle: async (credits: number) => {
      settled.push({ id, credits });
      return credits;
    },
    ...extra,
  };
}

async function createJob(store: MemoryJobStore, id: string, key = id): Promise<Job> {
  return (await store.createOrReuse({ id, key, language: "auto", platform: null, ownerUserId: null })).job;
}

async function waitUntil(check: () => Promise<boolean> | boolean, timeoutMs = 2000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(5, undefined);
  }
}

describe("JobRunner outcomes", () => {
  it("stores the transcript, charges credits and settles the hold once on success", async () => {
    const worker: MediaWorker = { transcribe: async () => transcriptFixture(1500) };
    const { store, runner, settled } = setup(worker);
    const job = await createJob(store, "job_1");
    runner.submit(job, sourceFor(settled, "job_1"));
    await waitUntil(async () => (await store.get("job_1"))?.status === "succeeded");
    await waitUntil(() => settled.length > 0);
    const done = await store.get("job_1");
    expect(done?.creditsCharged).toBe(3);
    expect(done?.result?.transcript_text).toBe("[00:00] Hello there");
    expect(settled).toEqual([{ id: "job_1", credits: 3 }]);
  });

  it("records the typed failure code and settles with zero credits (PRD 20.5)", async () => {
    const worker: MediaWorker = { transcribe: async () => Promise.reject(new MediaWorkerError("blocked_bot_check")) };
    const { store, runner, settled } = setup(worker);
    const job = await createJob(store, "job_1");
    runner.submit(job, sourceFor(settled, "job_1"));
    await waitUntil(async () => (await store.get("job_1"))?.status === "failed");
    await waitUntil(() => settled.length > 0);
    expect((await store.get("job_1"))?.failure).toBe("blocked_bot_check");
    expect(settled).toEqual([{ id: "job_1", credits: 0 }]);
  });

  it("maps unexpected exceptions to worker_failed without leaking their message", async () => {
    const worker: MediaWorker = { transcribe: async () => Promise.reject(new Error("boom: secret path /etc")) };
    const { store, runner, settled } = setup(worker);
    const job = await createJob(store, "job_1");
    runner.submit(job, sourceFor(settled, "job_1"));
    await waitUntil(async () => (await store.get("job_1"))?.status === "failed");
    expect((await store.get("job_1"))?.failure).toBe("worker_failed");
  });

  it("passes the per-run maxSeconds to the worker", async () => {
    const seen: WorkerRequest[] = [];
    const worker: MediaWorker = {
      transcribe: async (request) => {
        seen.push(request);
        return transcriptFixture();
      },
    };
    const { store, runner, settled } = setup(worker);
    runner.submit(await createJob(store, "job_1"), sourceFor(settled, "job_1", { maxSeconds: 600 }));
    await waitUntil(() => settled.length > 0);
    expect(seen[0]?.maxSeconds).toBe(600);
  });

  it("runs the cleanup hook exactly once, whatever the outcome", async () => {
    const worker: MediaWorker = { transcribe: async () => Promise.reject(new MediaWorkerError("no_speech")) };
    const { store, runner, settled } = setup(worker);
    const cleanup = vi.fn(async () => undefined);
    const job = await createJob(store, "job_1");
    runner.submit(job, sourceFor(settled, "job_1", { cleanup }));
    await waitUntil(() => cleanup.mock.calls.length > 0);
    expect(cleanup).toHaveBeenCalledTimes(1);
  });

  it("does not fail the job when the cleanup hook throws", async () => {
    const worker: MediaWorker = { transcribe: async () => transcriptFixture() };
    const { store, runner, settled } = setup(worker);
    const job = await createJob(store, "job_1");
    runner.submit(job, sourceFor(settled, "job_1", { cleanup: () => Promise.reject(new Error("EBUSY")) }));
    await waitUntil(async () => (await store.get("job_1"))?.status === "succeeded");
  });

  it("still settles the hold, with zero, when the store cannot record the result", async () => {
    const worker: MediaWorker = { transcribe: async () => transcriptFixture() };
    const inner = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const job = await createJob(inner, "job_1");
    // Every store call goes through to the real store, except recording a success.
    const store = new Proxy(inner, {
      get(target, property, receiver) {
        if (property !== "update") return Reflect.get(target, property, receiver);
        return (id: string, patch: JobPatch) => {
          if (patch.status === "succeeded") return Promise.reject(new Error("disk full"));
          return target.update(id, patch);
        };
      },
    });
    const runner = new JobRunner({ store, worker, concurrency: 1, creditsFor: () => 1 });
    const settled: Settlement[] = [];
    runner.submit(job, sourceFor(settled, "job_1"));
    await waitUntil(() => settled.length > 0);
    expect(settled).toEqual([{ id: "job_1", credits: 0 }]);
  });
});

describe("JobRunner concurrency", () => {
  it("never runs more than the configured number of worker calls at once", async () => {
    let active = 0;
    let peak = 0;
    const worker: MediaWorker = {
      transcribe: async (_request: WorkerRequest) => {
        active += 1;
        peak = Math.max(peak, active);
        await delay(20, undefined);
        active -= 1;
        return transcriptFixture();
      },
    };
    const { store, runner, settled } = setup(worker, 2);
    const ids = ["job_a", "job_b", "job_c", "job_d", "job_e"];
    for (const id of ids) runner.submit(await createJob(store, id), sourceFor(settled, id));
    await waitUntil(async () => (await Promise.all(ids.map((id) => store.get(id)))).every((j) => j?.status === "succeeded"));
    expect(peak).toBe(2);
    expect(runner.runningCount).toBe(0);
    expect(runner.queuedCount).toBe(0);
  });

  it("rejects a concurrency limit below one", () => {
    expect(() => setup({ transcribe: async () => transcriptFixture() }, 0)).toThrow(RangeError);
  });
});

describe("JobRunner failure handoff", () => {
  it("leaves a handed-off job running, unsettled and uncounted until the taker ends it", async () => {
    const worker: MediaWorker = {
      transcribe: async () => {
        throw new MediaWorkerError("blocked_bot_check", "bot_check");
      },
    };
    const store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const settled: Settlement[] = [];
    const recorded: string[] = [];
    const cleaned: string[] = [];
    const taken: Array<{ job: Job; source: JobSource }> = [];
    const runner = new JobRunner({
      store,
      worker,
      concurrency: 1,
      creditsFor: () => 1,
      recordOutcome: async (_job, outcome) => {
        recorded.push(outcome);
      },
      handoff: (job, source, code) => {
        if (code !== "blocked_bot_check") return false;
        taken.push({ job, source });
        return true;
      },
    });
    const job = await createJob(store, "job_h");
    runner.submit(job, sourceFor(settled, "job_h", { cleanup: async () => void cleaned.push("job_h") }));
    await waitUntil(() => taken.length === 1);
    await delay(20, undefined);
    expect((await store.get("job_h"))?.status).toBe("running");
    expect(settled).toEqual([]);
    expect(recorded).toEqual([]);
    expect(cleaned).toEqual([]);
    expect(runner.runningCount).toBe(0);

    const handed = taken[0];
    if (handed === undefined) throw new Error("not handed off");
    await runner.fail(handed.job, handed.source, "unavailable", "http_404");
    expect(await store.get("job_h")).toMatchObject({ status: "failed", failure: "unavailable" });
    expect(settled).toEqual([{ id: "job_h", credits: 0 }]);
    await waitUntil(() => recorded.length === 1);
    expect(recorded).toEqual(["unavailable"]);
    expect(cleaned).toEqual(["job_h"]);
  });

  it("applies adjustResult before the transcript is stored and billed", async () => {
    const worker: MediaWorker = { transcribe: async () => transcriptFixture(60) };
    const { store, runner, settled } = setup(worker);
    const job = await createJob(store, "job_a");
    runner.submit(
      job,
      sourceFor(settled, "job_a", { adjustResult: (t) => ({ ...t, source: { ...t.source, title: "Relayed", duration_seconds: 1200 } }) }),
    );
    await waitUntil(async () => (await store.get("job_a"))?.status === "succeeded");
    expect((await store.get("job_a"))?.result?.source.title).toBe("Relayed");
    await waitUntil(() => settled.length === 1);
    expect(settled).toEqual([{ id: "job_a", credits: 2 }]);
  });
});

describe("JobRunner partial transcripts", () => {
  const previous = { result: { ...partialFixture(600, 3000), limited_by: "length" as const }, creditsCharged: 1 };

  /** A stored partial that has been queued again, as the service leaves it. */
  async function continued(store: MemoryJobStore, id = "job_p"): Promise<Job> {
    await createJob(store, id);
    await store.update(id, { status: "succeeded", ...previous });
    const job = await store.requeuePartial(id);
    if (job === undefined) throw new Error("not requeued");
    return job;
  }

  it("records what limited the run, on partial transcripts only", async () => {
    const worker: MediaWorker = { transcribe: async (request) => (request.maxSeconds === 1200 ? partialFixture(1200, 3000) : transcriptFixture(60)) };
    const { store, runner, settled } = setup(worker);
    runner.submit(await createJob(store, "job_1"), sourceFor(settled, "job_1", { maxSeconds: 1200, limitedBy: "credits" }));
    runner.submit(await createJob(store, "job_2"), sourceFor(settled, "job_2", { maxSeconds: 600, limitedBy: "credits" }));
    await waitUntil(() => settled.length === 2);
    expect((await store.get("job_1"))?.result).toMatchObject({ transcribed_seconds: 1200, limited_by: "credits", limit_seconds: 1200 });
    expect((await store.get("job_2"))?.result).toEqual(transcriptFixture(60));
  });

  it("charges a continued run only for the difference and stores the total", async () => {
    const { store, runner, settled } = setup({ transcribe: async () => transcriptFixture(3000) });
    runner.submit(await continued(store), sourceFor(settled, "job_p", { previous }));
    await waitUntil(() => settled.length === 1);
    expect(await store.get("job_p")).toMatchObject({ status: "succeeded", creditsCharged: 5, result: { source: { duration_seconds: 3000 } } });
    expect(settled).toEqual([{ id: "job_p", credits: 4 }]);
  });

  it("puts the earlier transcript back, uncharged, when the continued run fails", async () => {
    const { store, runner, settled } = setup({ transcribe: async () => Promise.reject(new MediaWorkerError("too_long")) });
    runner.submit(await continued(store), sourceFor(settled, "job_p", { previous }));
    await waitUntil(() => settled.length === 1);
    expect(await store.get("job_p")).toMatchObject({ status: "succeeded", failure: null, ...previous });
    expect(settled).toEqual([{ id: "job_p", credits: 0 }]);
  });

  const line = (start: number, end: number) => ({ start, end, speaker: null, text: "Hello there" });
  const speaking = { ...previous, result: { ...previous.result, segments: [line(0, 2), line(520, 530)] } };

  it.each([
    ["a shorter partial", partialFixture(300, 3000)],
    ["a complete file that ends sooner", transcriptFixture(200)],
    ["a preview of a link that declares its full length", { ...transcriptFixture(5000), segments: [line(0, 2), line(20, 28)] }],
  ])("keeps the earlier transcript when the continued run returns %s", async (_name, result) => {
    const { store, runner, settled } = setup({ transcribe: async () => result });
    runner.submit(await continued(store), sourceFor(settled, "job_p", { previous: speaking }));
    await waitUntil(() => settled.length === 1);
    expect(await store.get("job_p")).toMatchObject({ status: "succeeded", ...speaking });
    expect(settled).toEqual([{ id: "job_p", credits: 0 }]);
  });

  it.each([
    ["whose lines pass the length it declares", { ...transcriptFixture(500), segments: [line(0, 2), line(2990, 3000)] }],
    ["that is silent from before the point the partial reached", { ...transcriptFixture(500), segments: [line(0, 2), line(520, 530)] }],
    ["of unknown length", { ...transcriptFixture(), segments: [line(0, 2), line(520, 530)], source: { ...transcriptFixture().source, duration_seconds: null } }],
  ])("replaces the partial with a complete transcript %s", async (_name, result) => {
    const { store, runner, settled } = setup({ transcribe: async () => result });
    runner.submit(await continued(store), sourceFor(settled, "job_p", { previous: speaking }));
    await waitUntil(() => settled.length === 1);
    expect(await store.get("job_p")).toMatchObject({ status: "succeeded", result });
  });

  it.each([
    ["the longer result", (patch: JobPatch) => patch.creditsCharged === 5],
    ["the start of the run", (patch: JobPatch) => patch.status === "running"],
  ])("puts the earlier transcript back, uncharged, when the store cannot record %s", async (_name, refused) => {
    const inner = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const job = await continued(inner);
    const store = new Proxy(inner, {
      get(target, property, receiver) {
        if (property !== "update") return Reflect.get(target, property, receiver);
        return (id: string, patch: JobPatch) => (refused(patch) ? Promise.reject(new Error("disk full")) : target.update(id, patch));
      },
    });
    const { runner, settled } = setup({ transcribe: async () => transcriptFixture(3000) }, 1, store);
    runner.submit(job, sourceFor(settled, "job_p", { previous }));
    await waitUntil(() => settled.length === 1);
    expect(await inner.get("job_p")).toMatchObject({ status: "succeeded", ...previous });
    expect(settled).toEqual([{ id: "job_p", credits: 0 }]);
  });

  it("puts the earlier transcript back when a handed-off continued run ends in failure", async () => {
    const taken: Array<{ job: Job; source: JobSource }> = [];
    const store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const settled: Settlement[] = [];
    const runner = new JobRunner({
      store,
      worker: { transcribe: async () => Promise.reject(new MediaWorkerError("blocked_bot_check")) },
      concurrency: 1,
      creditsFor: () => 1,
      handoff: (job, source) => taken.push({ job, source }) > 0,
    });
    runner.submit(await continued(store), sourceFor(settled, "job_p", { previous }));
    await waitUntil(() => taken.length === 1);
    expect((await store.get("job_p"))?.status).toBe("running");
    const handed = taken[0];
    if (handed === undefined) throw new Error("not handed off");
    await runner.fail(handed.job, handed.source, "too_long");
    expect(await store.get("job_p")).toMatchObject({ status: "succeeded", ...previous });
    expect(settled).toEqual([{ id: "job_p", credits: 0 }]);
  });

  it.each([
    ["succeeds", async () => transcriptFixture(), false],
    ["fails", async () => Promise.reject(new MediaWorkerError("no_speech")), false],
    ["cannot be started", async () => transcriptFixture(), true],
  ])("owns a job from submit until its run has settled, when it %s", async (_name, transcribe, storeDown) => {
    const { store, runner } = setup({ transcribe }, 1);
    const job = await createJob(store, "job_1");
    if (storeDown) store.update = async () => Promise.reject(new Error("disk full"));
    const ownedAtSettle: boolean[] = [];
    runner.submit(job, sourceFor([], "job_1", { settle: async (credits) => {
      ownedAtSettle.push(runner.owns("job_1"));
      return credits;
    } }));
    expect(runner.owns("job_1")).toBe(true);
    await waitUntil(() => !runner.owns("job_1"));
    expect(ownedAtSettle).toEqual([true]);
    expect(runner.ownedIds).toEqual([]);
  });

  it("owns a handed-off job until the taker's result or failure has settled", async () => {
    const taken: Array<{ job: Job; source: JobSource }> = [];
    const store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const runner = new JobRunner({
      store,
      worker: { transcribe: async ({ target }) => (target.kind === "file" ? transcriptFixture() : Promise.reject(new MediaWorkerError("blocked_bot_check"))) },
      concurrency: 1,
      creditsFor: () => 1,
      handoff: (job, source) => taken.push({ job, source }) > 0,
    });
    for (const id of ["job_1", "job_2"]) runner.submit(await createJob(store, id), sourceFor([], id));
    await waitUntil(() => taken.length === 2 && runner.runningCount === 0);
    expect(runner.ownedIds).toEqual(["job_1", "job_2"]);
    const [fetched, refused] = taken;
    if (fetched === undefined || refused === undefined) throw new Error("not handed off");
    runner.submit(fetched.job, { ...fetched.source, target: { kind: "file", path: "/tmp/a.mp3" } });
    await runner.fail(refused.job, refused.source, "unavailable");
    await waitUntil(() => runner.ownedIds.length === 0);
    expect((await store.get("job_1"))?.status).toBe("succeeded");
  });

  it("still owns a failed job that was submitted again before its first run had settled", async () => {
    let calls = 0;
    const { store, runner } = setup({ transcribe: async () => (++calls === 1 ? Promise.reject(new MediaWorkerError("unavailable")) : delay(60, transcriptFixture())) }, 2);
    let settledFirst = false;
    const settle = async (credits: number): Promise<number> => {
      await delay(20, undefined);
      settledFirst = true;
      return credits;
    };
    runner.submit(await createJob(store, "job_1"), sourceFor([], "job_1", { settle }));
    await waitUntil(async () => (await store.get("job_1"))?.status === "failed");
    const again = await store.requeueFailed("job_1");
    if (again === undefined) throw new Error("not requeued");
    runner.submit(again, sourceFor([], "job_1"));
    await waitUntil(() => settledFirst);
    await delay(5, undefined);
    expect(runner.owns("job_1")).toBe(true);
    await waitUntil(() => !runner.owns("job_1"));
    expect((await store.get("job_1"))?.status).toBe("succeeded");
  });

  it("lets a reader wait until a finished job has been charged", async () => {
    const { store, runner } = setup({ transcribe: async () => transcriptFixture() });
    let charged = false;
    const settle = async (credits: number): Promise<number> => {
      await delay(40, undefined);
      charged = true;
      return credits;
    };
    runner.submit(await createJob(store, "job_1"), sourceFor([], "job_1", { settle }));
    await waitUntil(async () => (await store.get("job_1"))?.status === "succeeded");
    expect(charged).toBe(false);
    await runner.whenSettled("job_1");
    expect(charged).toBe(true);
    await runner.whenSettled("job_unknown");
  });
});
