import { readdir, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { hasUnlimitedCredits } from "../../src/accounts/entitlement.js";
import { MemoryUserStore } from "../../src/accounts/memory-stores.js";
import type { NewUser, UserRecord } from "../../src/accounts/types.js";
import { mayUseApiKeys } from "../../src/api/identity.js";
import { Billing, UNLIMITED_ALLOWANCE_CREDITS, type HoldOutcome } from "../../src/billing/billing.js";
import { MemoryCreditLedger } from "../../src/billing/memory-credit-ledger.js";
import { nextPeriodStart, periodKey, unlimitedPeriodKey } from "../../src/billing/period.js";
import { planDefinition } from "../../src/billing/plans.js";
import type { Caller } from "../../src/caller.js";
import { JobRunner } from "../../src/jobs/job-runner.js";
import { TranscriptionService } from "../../src/jobs/transcription-service.js";
import { CreditQuota } from "../../src/quota/credit-quota.js";
import { createMemoryStores } from "../../src/stores.js";
import { UploadTokenStore } from "../../src/upload/tokens.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import { delay, FakeWorker } from "../helpers/fake-worker.js";
import { transcriptFixture } from "../helpers/fixtures.js";
import { setOperator } from "../helpers/operator.js";

const OCT_15 = Date.UTC(2026, 9, 15, 12);
const DAY = 86_400_000;
const SRC_DIR = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "src");

const OPERATOR: Caller = { kind: "account", userId: "usr_op", plan: "free", operator: true, unlimited: true };
const MEMBER: Caller = { kind: "account", userId: "usr_member", plan: "free", operator: false, unlimited: false };

function newUser(id: string): NewUser {
  return { id, email: `${id}@example.test`, passwordHash: "scrypt$unused", plan: "free", createdAt: OCT_15 };
}

describe("operator flag in the memory user store", () => {
  it("creates every account without the flag, even when the input carries it at runtime", async () => {
    const users = new MemoryUserStore();
    expect((await users.create(newUser("usr_plain"))).isOperator).toBe(false);
    // @ts-expect-error NewUser has no isOperator field.
    const forced: NewUser = { ...newUser("usr_forced"), isOperator: true };
    expect((await users.create(forced)).isOperator).toBe(false);
    expect((await users.findById("usr_forced"))?.isOperator).toBe(false);
  });

  it("reads the flag back once it is set in the store, and no account write turns it on or off", async () => {
    const users = new MemoryUserStore();
    await users.create(newUser("usr_a"));
    await users.create(newUser("usr_b"));
    expect(users.markOperator("usr_missing", true)).toBe(false);
    expect(users.markOperator("usr_a", true)).toBe(true);

    for (const id of ["usr_a", "usr_b"]) {
      await users.setPlan(id, "team");
      await users.setBillingInterval(id, "year");
      await users.setPassword(id, "scrypt$other");
      await users.markEmailVerified(id, OCT_15);
      await users.addBonusCredits(id, 500);
      await users.consumeBonus(id, 1);
      await users.addExtraSeat(id);
      await users.removeExtraSeat(id);
      await users.claimGrant(`grant_${id}`, id, "pack", OCT_15);
    }
    expect((await users.findById("usr_a"))?.isOperator).toBe(true);
    expect((await users.findByEmail("usr_a@example.test"))?.isOperator).toBe(true);
    expect((await users.findById("usr_b"))?.isOperator).toBe(false);
    // The plan is whatever it was set to: the flag does not move it.
    expect((await users.findById("usr_a"))?.plan).toBe("team");
  });
});

/** These read every source file, which can pass the default 5 s on a busy disk. */
const SCAN_TIMEOUT_MS = 60_000;

describe("operator flag cannot be written by the application", () => {
  async function sourceFiles(dir: string): Promise<string[]> {
    const entries = await readdir(dir, { withFileTypes: true });
    const nested = await Promise.all(
      entries.map((entry) => {
        const path = join(dir, entry.name);
        if (entry.isDirectory()) return sourceFiles(path);
        return entry.name.endsWith(".ts") ? [path] : [];
      }),
    );
    return nested.flat();
  }

  it("names the column only where the Postgres row is read", { timeout: SCAN_TIMEOUT_MS }, async () => {
    const mentions: string[] = [];
    for (const file of await sourceFiles(SRC_DIR)) {
      const text = await readFile(file, "utf8");
      text.split("\n").forEach((line) => {
        if (line.includes("is_operator")) mentions.push(`${file.slice(SRC_DIR.length + 1).replace(/\\/g, "/")}: ${line.trim()}`);
      });
    }
    // The row type and the mapper, plus one comment in the memory store. No INSERT, UPDATE or SET names the column.
    expect(mentions.filter((line) => !line.startsWith("db/pg-accounts.ts") && !line.includes("* Stands in for"))).toEqual([]);
    expect(mentions.filter((line) => /insert|update|set\s/i.test(line) && !line.includes("* Stands in for"))).toEqual([]);
  });

  it("assigns `isOperator` only from the stored row, from false, or in the store-only test hook", { timeout: SCAN_TIMEOUT_MS }, async () => {
    const assignments: string[] = [];
    for (const file of await sourceFiles(SRC_DIR)) {
      const text = await readFile(file, "utf8");
      text.split("\n").forEach((line) => {
        if (/isOperator\s*[:=](?!=)/.test(line) || /[{,]\s*isOperator\s*[,}]/.test(line)) assignments.push(line.trim());
      });
    }
    expect(assignments.sort()).toEqual(
      [
        "readonly isOperator: boolean;",
        "isOperator: false,",
        "markOperator(id: string, isOperator: boolean): boolean {",
        "this.byId.set(id, { ...user, isOperator });",
        "isOperator: row.is_operator === true,",
      ].sort(),
    );
  });

  it("keeps the flag out of the UserStore interface", async () => {
    const types = await readFile(join(SRC_DIR, "accounts", "types.ts"), "utf8");
    const store = types.slice(types.indexOf("export interface UserStore"), types.indexOf("export interface SessionRecord"));
    expect(store).toContain("setPlan");
    expect(store).not.toMatch(/operator/i);
  });
});

describe("Billing for an operator", () => {
  function setup(startingBonus = 0) {
    let bonus = startingBonus;
    let consumed = 0;
    const ledger = new MemoryCreditLedger();
    const billing = new Billing({
      quota: new CreditQuota({ allowance: 5, windowMs: DAY, now: () => OCT_15 }),
      ledger,
      now: () => OCT_15,
      bonus: {
        get: async () => bonus,
        consume: async (_userId, credits) => {
          consumed += credits;
          bonus = Math.max(0, bonus - credits);
        },
      },
    });
    return { billing, ledger, bonus: () => bonus, consumed: () => consumed };
  }

  /** Spends the whole monthly allowance of a free account, the state in which a member is refused. */
  async function spendMonthly(ledger: MemoryCreditLedger, userId: string): Promise<number> {
    const monthly = planDefinition("free").monthlyCredits;
    const period = periodKey(OCT_15);
    await ledger.reserve({ userId, jobId: "spent", runKey: `spent_${userId}`, period, credits: monthly, allowance: monthly, now: OCT_15 });
    await ledger.settle({ userId, jobId: "spent", runKey: `spent_${userId}`, period, reserved: monthly, charged: monthly, now: OCT_15 });
    return monthly;
  }

  it("is never refused for quota, with the plan allowance spent and no pack credits", async () => {
    const { billing, ledger } = setup(0);
    const monthly = await spendMonthly(ledger, "usr_op");
    const outcomes: HoldOutcome[] = [];
    for (let i = 0; i < 50; i += 1) outcomes.push(await billing.hold(OPERATOR, `job_${i}`));
    expect(outcomes.every((outcome) => outcome.ok)).toBe(true);
    for (const outcome of outcomes) if (outcome.ok) await outcome.hold.settle(18);
    // The usage is still written to the ledger, uncapped, but apart from what paid runs are checked against.
    expect(await ledger.used("usr_op", unlimitedPeriodKey(OCT_15))).toBe(50 * 18);
    expect(await ledger.used("usr_op", periodKey(OCT_15))).toBe(monthly);
    expect((await billing.accountSnapshot("usr_op", "free", true)).used).toBe(monthly + 50 * 18);
  });

  it("leaves pack credits untouched however much an operator run costs", async () => {
    const { billing, ledger, bonus, consumed } = setup(7);
    await spendMonthly(ledger, "usr_op");
    const outcome = await billing.hold(OPERATOR, "job_1");
    if (!outcome.ok) throw new Error("expected a hold");
    await outcome.hold.settle(40);
    expect(bonus()).toBe(7);
    expect(consumed()).toBe(0);
  });

  it("settles once: a repeated settle neither releases nor charges twice, and a failed run costs nothing", async () => {
    const { billing, ledger } = setup();
    const period = unlimitedPeriodKey(OCT_15);
    const first = await billing.hold(OPERATOR, "job_1");
    if (!first.ok) throw new Error("expected a hold");
    expect(await ledger.used("usr_op", period)).toBe(1);
    await first.hold.settle(3);
    await first.hold.settle(3);
    expect(await ledger.used("usr_op", period)).toBe(3);

    const failed = await billing.hold(OPERATOR, "job_2");
    if (!failed.ok) throw new Error("expected a hold");
    await failed.hold.settle(0);
    await failed.hold.settle(-5);
    expect(await ledger.used("usr_op", period)).toBe(3);
  });

  it("reports a finite allowance and remaining figure, with the real usage and pack balance", async () => {
    const { billing, ledger } = setup(7);
    expect(await billing.accountSnapshot("usr_op", "free", true)).toEqual({
      remaining: UNLIMITED_ALLOWANCE_CREDITS + 7,
      allowance: UNLIMITED_ALLOWANCE_CREDITS,
      used: 0,
      bonus: 7,
      resetsAt: nextPeriodStart(OCT_15),
    });
    const monthly = await spendMonthly(ledger, "usr_op");
    const snapshot = await billing.accountSnapshot("usr_op", "free", true);
    expect(snapshot.used).toBe(monthly);
    expect(snapshot.remaining).toBe(UNLIMITED_ALLOWANCE_CREDITS - monthly + 7);
    expect(await billing.remaining(OPERATOR)).toBe(snapshot.remaining);
    expect(Number.isSafeInteger(snapshot.remaining) && Number.isSafeInteger(snapshot.allowance)).toBe(true);
    // Usage beyond the reported allowance still never goes negative and still never refuses a run.
    await ledger.reserve({ userId: "usr_op", jobId: "huge", runKey: "huge", period: periodKey(OCT_15), credits: 2 * UNLIMITED_ALLOWANCE_CREDITS, allowance: Number.MAX_SAFE_INTEGER, now: OCT_15 });
    expect((await billing.accountSnapshot("usr_op", "free", true)).remaining).toBe(7);
    expect((await billing.hold(OPERATOR, "job_after")).ok).toBe(true);
  });

  it("changes nothing for an account without the flag", async () => {
    const { billing, ledger, bonus } = setup(1);
    const monthly = await spendMonthly(ledger, "usr_member");
    expect(await billing.accountSnapshot("usr_member", "free")).toMatchObject({ allowance: monthly, used: monthly, bonus: 1, remaining: 1 });
    expect(await billing.accountSnapshot("usr_member", "free", false)).toMatchObject({ allowance: monthly, remaining: 1 });
    const accepted = await billing.hold(MEMBER, "job_1");
    if (!accepted.ok) throw new Error("expected the pack credit to cover one run");
    expect(await billing.hold(MEMBER, "job_2")).toEqual({ ok: false, resetAt: nextPeriodStart(OCT_15) });
    await accepted.hold.settle(5);
    // Capped at the budget, and the pack credit is spent.
    expect(await ledger.used("usr_member", periodKey(OCT_15))).toBe(monthly + 1);
    expect(bonus()).toBe(0);
  });
});

describe("longest video for an operator", () => {
  const MEDIA_MAX_SECONDS = 2 * 3600;
  const URL_A = "https://example.com/video/aaaaaaaaaaa";

  function build(worker: FakeWorker) {
    const now = () => OCT_15;
    const stores = createMemoryStores({
      ttl: { activeMs: 3_600_000, succeededMs: DAY, accountSucceededMs: 7 * DAY, failedMs: 3_600_000 },
      now,
    });
    const billing = new Billing({ quota: new CreditQuota({ allowance: 5, windowMs: DAY, now }), ledger: stores.ledger, now });
    const runner = new JobRunner({ store: stores.jobs, worker, concurrency: 2, creditsFor: () => 1 });
    const service = new TranscriptionService({
      store: stores.jobs,
      runner,
      billing,
      users: stores.users,
      uploads: new UploadTokenStore({ ttlMs: 3_600_000, now }),
      now: Date.now,
      sleep: (ms) => delay(ms, undefined),
      mediaMaxSeconds: MEDIA_MAX_SECONDS,
    });
    return { service, runner, stores };
  }

  async function settleRuns(runner: JobRunner): Promise<void> {
    for (let i = 0; i < 200 && (runner.runningCount > 0 || runner.queuedCount > 0); i += 1) await delay(5, undefined);
  }

  function callerFor(user: UserRecord): Caller {
    return { kind: "account", userId: user.id, plan: user.plan, operator: user.isOperator, unlimited: hasUnlimitedCredits(user) };
  }

  it("gives a free operator the server cap, and a free member the plan's cap", async () => {
    const worker = new FakeWorker();
    const { service, runner, stores } = build(worker);
    await stores.users.create(newUser("usr_op"));
    await stores.users.create(newUser("usr_member"));
    await setOperator(stores, "usr_op");
    const operator = await stores.users.findById("usr_op");
    const member = await stores.users.findById("usr_member");
    if (operator === undefined || member === undefined) throw new Error("accounts missing");

    await service.request({ canonicalUrl: URL_A, platform: "public", language: "auto", caller: callerFor(operator) });
    await service.request({ canonicalUrl: URL_A, platform: "public", language: "auto", caller: callerFor(member) });
    await settleRuns(runner);
    expect(worker.requests.map((request) => request.maxSeconds)).toEqual([MEDIA_MAX_SECONDS, planDefinition("free").maxVideoSeconds]);
  });

  it("never passes the server cap, even on a plan that allows longer videos", async () => {
    const worker = new FakeWorker();
    const { service, runner, stores } = build(worker);
    await stores.users.create(newUser("usr_op"));
    await stores.users.setPlan("usr_op", "team");
    await setOperator(stores, "usr_op");
    const operator = await stores.users.findById("usr_op");
    if (operator === undefined) throw new Error("account missing");
    expect(planDefinition("team").maxVideoSeconds).toBeGreaterThan(MEDIA_MAX_SECONDS);
    await service.request({ canonicalUrl: URL_A, platform: "public", language: "auto", caller: callerFor(operator) });
    await settleRuns(runner);
    expect(worker.requests[0]?.maxSeconds).toBe(MEDIA_MAX_SECONDS);
  });

  it("reads the flag from the owner's row when an upload continues a failed job", async () => {
    const worker = new FakeWorker(async (_request, call) => {
      if (call === 0) throw new MediaWorkerError("blocked_bot_check");
      return transcriptFixture();
    });
    const { service, runner, stores } = build(worker);
    await stores.users.create(newUser("usr_op"));
    // The job starts while the account is an ordinary free account, and the flag is set afterwards.
    const outcome = await service.request({ canonicalUrl: URL_A, platform: "public", language: "auto", caller: { kind: "account", userId: "usr_op", plan: "free", operator: false, unlimited: false } });
    if (outcome.kind !== "job") throw new Error("expected a job");
    await settleRuns(runner);
    await setOperator(stores, "usr_op");
    // Spend the plan's whole allowance: the continuation must still be accepted.
    const monthly = planDefinition("free").monthlyCredits;
    await stores.ledger.reserve({ userId: "usr_op", jobId: "spent", runKey: "spent", period: periodKey(OCT_15), credits: monthly, allowance: monthly, now: OCT_15 });

    const started = await service.continueFailedJob(outcome.job.id, { path: "/tmp/upload.mp4", cleanup: async () => undefined }, "uploader");
    expect(started).toBe("accepted");
    await settleRuns(runner);
    expect(worker.requests.map((request) => request.maxSeconds)).toEqual([planDefinition("free").maxVideoSeconds, MEDIA_MAX_SECONDS]);
  });
});

describe("REST API key gate", () => {
  const base: UserRecord = {
    id: "usr_1",
    email: "one@example.test",
    passwordHash: "scrypt$unused",
    plan: "free",
    billingInterval: null,
    bonusCredits: 0,
    extraSeats: 0,
    emailVerifiedAt: null,
    createdAt: OCT_15,
    isOperator: false,
    promoUnlimited: false,
  };

  it("allows Team accounts and operator accounts, and nobody else, a promo code included", () => {
    expect(mayUseApiKeys(base)).toBe(false);
    expect(mayUseApiKeys({ ...base, plan: "creator" })).toBe(false);
    expect(mayUseApiKeys({ ...base, plan: "pro" })).toBe(false);
    expect(mayUseApiKeys({ ...base, plan: "team" })).toBe(true);
    expect(mayUseApiKeys({ ...base, isOperator: true })).toBe(true);
    expect(mayUseApiKeys({ ...base, plan: "pro", isOperator: true })).toBe(true);
    expect(mayUseApiKeys({ ...base, promoUnlimited: true })).toBe(false);
    expect(mayUseApiKeys({ ...base, plan: "pro", promoUnlimited: true })).toBe(false);
  });
});
