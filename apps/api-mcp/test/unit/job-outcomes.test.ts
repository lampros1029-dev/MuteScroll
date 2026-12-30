import { afterEach, describe, expect, it, vi } from "vitest";

import { UNKNOWN_JOB_CLIENT } from "../../src/jobs/client.js";
import { MemoryJobOutcomeStore, recordJobOutcome, utcDay, type JobOutcome } from "../../src/jobs/job-outcomes.js";
import { JobRunner, type JobSource } from "../../src/jobs/job-runner.js";
import { MemoryJobStore } from "../../src/jobs/memory-job-store.js";
import type { Job } from "../../src/jobs/types.js";
import { logEvent } from "../../src/log.js";
import { MemoryOAuthStore } from "../../src/oauth/memory-store.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import type { MediaWorker } from "../../src/worker/types.js";
import { transcriptFixture } from "../helpers/fixtures.js";
import { delay } from "../helpers/fake-worker.js";

const TTL = { activeMs: 60_000, succeededMs: 60_000, accountSucceededMs: 60_000, failedMs: 60_000 };
const DEC_8 = Date.UTC(2026, 11, 8, 23, 59);

async function waitUntil(check: () => Promise<boolean> | boolean, timeoutMs = 2000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(5, undefined);
  }
}

function source(): JobSource {
  return { target: { kind: "url", url: "https://example.com/video/sample" }, language: "auto", maxSeconds: 3600, settle: async (credits) => credits };
}

describe("MemoryJobOutcomeStore", () => {
  it("adds one per record and groups by day, outcome and client", async () => {
    const store = new MemoryJobOutcomeStore();
    await store.record({ day: "2026-12-08", outcome: "succeeded", client: "web" });
    await store.record({ day: "2026-12-08", outcome: "succeeded", client: "web" });
    await store.record({ day: "2026-12-08", outcome: "blocked_bot_check", client: "web" });
    await store.record({ day: "2026-12-08", outcome: "blocked_bot_check", client: "claude" });
    await store.record({ day: "2026-12-07", outcome: "no_speech", client: "other" });
    expect(await store.listSince("2026-12-01")).toEqual([
      { day: "2026-12-07", outcome: "no_speech", client: "other", count: 1 },
      { day: "2026-12-08", outcome: "blocked_bot_check", client: "claude", count: 1 },
      { day: "2026-12-08", outcome: "blocked_bot_check", client: "web", count: 1 },
      { day: "2026-12-08", outcome: "succeeded", client: "web", count: 2 },
    ]);
  });

  it("leaves out days before the requested one", async () => {
    const store = new MemoryJobOutcomeStore();
    await store.record({ day: "2026-12-07", outcome: "succeeded", client: "web" });
    await store.record({ day: "2026-12-08", outcome: "succeeded", client: "web" });
    expect((await store.listSince("2026-12-08")).map((row) => row.day)).toEqual(["2026-12-08"]);
  });
});

describe("recordJobOutcome", () => {
  it("counts under the UTC day the job ended and the job-clients label", async () => {
    const jobOutcomes = new MemoryJobOutcomeStore();
    const oauth = new MemoryOAuthStore();
    await oauth.saveClient({ id: "oac_1", name: "Some Connector", redirectUris: ["https://claude.ai/api/mcp/auth_callback"], secretHash: null, createdAt: DEC_8 });
    const job = { id: "job_1", client: { ...UNKNOWN_JOB_CLIENT, source: "mcp", oauthClientId: "oac_1" } } as Job;
    await recordJobOutcome({ jobOutcomes, oauth }, job, "retrieval_failed", DEC_8);
    await recordJobOutcome({ jobOutcomes, oauth }, { id: "job_2", client: { ...UNKNOWN_JOB_CLIENT, source: "web" } } as Job, "succeeded", DEC_8 + 60_000);
    expect(utcDay(DEC_8 + 60_000)).toBe("2026-12-09");
    expect(await jobOutcomes.listSince("2026-12-01")).toEqual([
      { day: "2026-12-08", outcome: "retrieval_failed", client: "claude", count: 1 },
      { day: "2026-12-09", outcome: "succeeded", client: "web", count: 1 },
    ]);
  });
});

describe("JobRunner outcome counting", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("reports succeeded and the failure code once each", async () => {
    const seen: Array<{ id: string; outcome: JobOutcome }> = [];
    const worker: MediaWorker = {
      transcribe: async (request) => {
        if (request.language === "el") throw new MediaWorkerError("blocked_bot_check");
        return transcriptFixture();
      },
    };
    const store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const runner = new JobRunner({
      store,
      worker,
      concurrency: 1,
      creditsFor: () => 1,
      recordOutcome: async (job, outcome) => {
        seen.push({ id: job.id, outcome });
      },
    });
    const ok = (await store.createOrReuse({ id: "job_ok", key: "a", language: "auto", platform: null, ownerUserId: null })).job;
    const bad = (await store.createOrReuse({ id: "job_bad", key: "b", language: "el", platform: null, ownerUserId: null })).job;
    runner.submit(ok, source());
    runner.submit(bad, { ...source(), language: "el" });
    await waitUntil(() => seen.length === 2);
    expect(seen).toEqual([
      { id: "job_ok", outcome: "succeeded" },
      { id: "job_bad", outcome: "blocked_bot_check" },
    ]);
  });

  it("finishes and settles the job when the counter throws, and logs that without details", async () => {
    const lines: string[] = [];
    vi.spyOn(console, "log").mockImplementation((line: string) => {
      lines.push(line);
    });
    const store = new MemoryJobStore({ ttl: TTL, now: () => Date.now() });
    const settled: number[] = [];
    const runner = new JobRunner({
      store,
      worker: { transcribe: async () => transcriptFixture() },
      concurrency: 1,
      creditsFor: () => 1,
      recordOutcome: () => {
        throw new Error("connection refused postgres://user:hunter2@db");
      },
    });
    const job = (await store.createOrReuse({ id: "job_1", key: "a", language: "auto", platform: null, ownerUserId: null })).job;
    runner.submit(job, { ...source(), settle: async (credits) => {
      settled.push(credits);
      return credits;
    } });
    await waitUntil(() => settled.length > 0);
    await waitUntil(() => lines.some((line) => line.includes("job.outcome_record_failed")));
    expect((await store.get("job_1"))?.status).toBe("succeeded");
    expect(settled).toEqual([1]);
    expect(lines.join("\n")).not.toContain("hunter2");
  });
});

describe("logEvent", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("writes one JSON line whose message names the event and its fields, and keeps the fields", () => {
    const lines: string[] = [];
    vi.spyOn(console, "log").mockImplementation((line: string) => {
      lines.push(line);
    });
    logEvent("job.failed", { job_id: "job_1", code: "blocked_bot_check" });
    logEvent("db.pool_error");
    expect(lines).toHaveLength(2);
    expect(JSON.parse(lines[0] ?? "")).toMatchObject({
      level: "info",
      message: "job.failed job_id=job_1 code=blocked_bot_check",
      event: "job.failed",
      job_id: "job_1",
      code: "blocked_bot_check",
    });
    expect(JSON.parse(lines[1] ?? "")).toMatchObject({ message: "db.pool_error", event: "db.pool_error" });
  });
});
