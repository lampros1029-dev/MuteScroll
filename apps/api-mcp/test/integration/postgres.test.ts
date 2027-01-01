import { randomUUID } from "node:crypto";

import { describe, expect, it } from "vitest";

import { EmailTakenError } from "../../src/accounts/types.js";
import { loadMigrations, MigrationError, pendingMigrations, runMigrations } from "../../src/db/migrate.js";
import { LiveJobConflictError } from "../../src/jobs/job-store.js";
import { partialFixture, transcriptFixture } from "../helpers/fixtures.js";
import { openPostgresFixture, POSTGRES_AVAILABLE } from "../helpers/postgres.js";

const TTL = { activeMs: 60_000, succeededMs: 60_000, accountSucceededMs: 120_000, failedMs: 60_000 };
const OCT_15 = Date.UTC(2026, 9, 15, 12);
const CODE_A = "a".repeat(64);

/**
 * Runs only when TEST_DATABASE_URL is set (for example `postgres://postgres:pw@localhost:55432/ms`).
 * Every test gets its own schema, so the database is never shared between tests.
 */
describe.skipIf(!POSTGRES_AVAILABLE)("Postgres stores against a real database", () => {
  it("applies the schema once, records checksums, and a second run changes nothing", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const recorded = await fixture.pool.query<{ name: string; checksum: string }>("SELECT name, checksum FROM schema_migrations");
      const files = await loadMigrations();
      expect(recorded.rows).toEqual(files.map((file) => ({ name: file.name, checksum: file.checksum })));
      expect(await pendingMigrations(fixture.pool)).toEqual([]);
      expect(await runMigrations(fixture.pool)).toEqual([]);
    } finally {
      await fixture.close();
    }
  });

  it("reports the schema as pending before it is applied, then applies it", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15, false);
    try {
      const names = (await loadMigrations()).map((migration) => migration.name);
      expect(await pendingMigrations(fixture.pool)).toEqual(names);
      expect(await runMigrations(fixture.pool)).toEqual(names);
      expect(await pendingMigrations(fixture.pool)).toEqual([]);
    } finally {
      await fixture.close();
    }
  });

  it("lets servers that start together apply each migration once", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15, false);
    try {
      const names = (await loadMigrations()).map((migration) => migration.name);
      const applied = await Promise.all([fixture.stores.migrate(), fixture.stores.migrate(), fixture.stores.migrate()]);
      expect(applied.flat()).toEqual(names);
    } finally {
      await fixture.close();
    }
  });

  it("refuses to run when an applied migration has been edited", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.pool.query("UPDATE schema_migrations SET checksum = 'edited-after-apply'");
      expect(await pendingMigrations(fixture.pool)).toEqual((await loadMigrations()).map((migration) => migration.name));
      await expect(runMigrations(fixture.pool)).rejects.toBeInstanceOf(MigrationError);
    } finally {
      await fixture.close();
    }
  });

  it("serialises concurrent reservations so the allowance is never exceeded", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const user = await fixture.stores.users.create({ id: "usr_race", email: "race@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const outcomes = await Promise.all(
        Array.from({ length: 20 }, (_, index) =>
          fixture.stores.ledger.reserve({ userId: user.id, jobId: `job_${index}`, runKey: `run_${index}`, period: "2026-10", credits: 1, allowance: 5, now: OCT_15 }),
        ),
      );
      expect(outcomes.filter((outcome) => outcome.ok)).toHaveLength(5);
      expect(await fixture.stores.ledger.used(user.id, "2026-10")).toBe(5);
    } finally {
      await fixture.close();
    }
  });

  it("settles a run once: a repeated settle neither releases nor charges twice", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.stores.users.create({ id: "usr_1", email: "ledger@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const ledger = fixture.stores.ledger;
      const run = { userId: "usr_1", jobId: "job_1", runKey: "run_1", period: "2026-10", now: OCT_15 };
      await ledger.reserve({ ...run, credits: 1, allowance: 20 });
      await ledger.settle({ ...run, reserved: 1, charged: 3 });
      await ledger.settle({ ...run, reserved: 1, charged: 3 });
      expect(await ledger.used("usr_1", "2026-10")).toBe(3);
      await ledger.reserve({ ...run, runKey: "run_2", jobId: "job_2", credits: 1, allowance: 20 });
      await ledger.settle({ ...run, runKey: "run_2", jobId: "job_2", reserved: 1, charged: 0 });
      expect(await ledger.used("usr_1", "2026-10")).toBe(3);
    } finally {
      await fixture.close();
    }
  });

  it("releases stale holds once in the database, and a late settle does not release them twice", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.stores.users.create({ id: "usr_stale", email: "stale@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const ledger = fixture.stores.ledger;
      await ledger.reserve({ userId: "usr_stale", jobId: "job_a", runKey: "run_a", period: "2026-10", credits: 1, allowance: 20, now: OCT_15 });
      await ledger.reserve({ userId: "usr_stale", jobId: "job_b", runKey: "run_b", period: "2026-10", credits: 1, allowance: 20, now: OCT_15 + 10_000 });
      expect(await ledger.releaseStaleHolds(OCT_15 + 5_000, OCT_15 + 20_000)).toBe(1);
      expect(await ledger.releaseStaleHolds(OCT_15 + 5_000, OCT_15 + 30_000)).toBe(0);
      expect(await ledger.used("usr_stale", "2026-10")).toBe(1);
      await ledger.settle({ userId: "usr_stale", jobId: "job_a", runKey: "run_a", period: "2026-10", reserved: 1, charged: 4, now: OCT_15 + 40_000 });
      expect(await ledger.used("usr_stale", "2026-10")).toBe(5);
    } finally {
      await fixture.close();
    }
  });

  it("keeps the ledger append-only in the database itself", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.stores.users.create({ id: "usr_1", email: "append@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      await fixture.stores.ledger.reserve({ userId: "usr_1", jobId: "job_1", runKey: "run_1", period: "2026-10", credits: 1, allowance: 5, now: OCT_15 });
      await expect(fixture.pool.query("UPDATE credit_ledger SET credits = 99")).rejects.toThrow(/append-only/);
      await expect(fixture.pool.query("DELETE FROM credit_ledger")).rejects.toThrow(/append-only/);
    } finally {
      await fixture.close();
    }
  });

  it("creates exactly one live job for concurrent requests with the same key", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const jobs = fixture.stores.jobs;
      const outcomes = await Promise.all(
        Array.from({ length: 10 }, (_, index) =>
          jobs.createOrReuse({ id: `job_${index}`, key: "anonymous|https://x|auto", language: "auto", platform: "public", ownerUserId: null }),
        ),
      );
      expect(outcomes.filter((outcome) => outcome.created)).toHaveLength(1);
      expect(new Set(outcomes.map((outcome) => outcome.job.id)).size).toBe(1);
    } finally {
      await fixture.close();
    }
  });

  it("lets an expired job stop blocking its key", async () => {
    const fixture = await openPostgresFixture({ ...TTL, activeMs: 1 }, Date.now);
    try {
      await fixture.stores.jobs.createOrReuse({ id: "job_old", key: "k-expired", language: "auto", platform: null, ownerUserId: null });
      await new Promise((resolve) => setTimeout(resolve, 25));
      const fresh = await fixture.stores.jobs.createOrReuse({ id: "job_new", key: "k-expired", language: "auto", platform: null, ownerUserId: null });
      expect(fresh.created).toBe(true);
    } finally {
      await fixture.close();
    }
  });

  it("refuses to re-queue a failed job while another live job holds its key, and re-queues it otherwise", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const jobs = fixture.stores.jobs;
      await jobs.createOrReuse({ id: "job_a", key: "k-requeue", language: "auto", platform: null, ownerUserId: null });
      await jobs.update("job_a", { status: "failed", failure: "retrieval_failed" });
      await jobs.createOrReuse({ id: "job_b", key: "k-requeue", language: "auto", platform: null, ownerUserId: null });
      await expect(jobs.requeueFailed("job_a")).rejects.toBeInstanceOf(LiveJobConflictError);

      await jobs.update("job_b", { status: "failed", failure: "no_speech" });
      expect((await jobs.requeueFailed("job_a"))?.status).toBe("queued");
      expect((await jobs.findReusable("k-requeue"))?.id).toBe("job_a");
    } finally {
      await fixture.close();
    }
  });

  it("re-queues a partial transcript for exactly one of many simultaneous calls, and keeps its result and charge", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const jobs = fixture.stores.jobs;
      const partial = { ...partialFixture(600.25, 8043), limited_by: "length" as const, limit_seconds: 600.25 };
      await fixture.stores.users.create({ id: "usr_p", email: "partial@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      await jobs.createOrReuse({ id: "job_p", key: "user:usr_p|v|auto", language: "auto", platform: "public", ownerUserId: "usr_p" });
      expect(await jobs.requeuePartial("job_p")).toBeUndefined();
      await jobs.update("job_p", { status: "succeeded", result: partial, creditsCharged: 2 });

      expect(await jobs.requeuePartial("job_p", 300)).toBeUndefined();
      const outcomes = await Promise.all(Array.from({ length: 8 }, () => jobs.requeuePartial("job_p", 600.25)));
      const won = outcomes.filter((job) => job !== undefined);
      expect(won).toHaveLength(1);
      expect(won[0]).toMatchObject({ id: "job_p", status: "queued", result: partial, creditsCharged: 2 });
      expect((await jobs.findReusable("user:usr_p|v|auto"))?.status).toBe("queued");

      await jobs.update("job_p", { status: "succeeded", result: { ...transcriptFixture(), transcribed_seconds: null } });
      expect(await jobs.requeuePartial("job_p")).toBeUndefined();
      expect(await jobs.requeuePartial("job_missing")).toBeUndefined();
    } finally {
      await fixture.close();
    }
  });

  it("gives a partial transcript back when its continued run never ended, and prunes other stuck jobs", async () => {
    let clock = OCT_15;
    const fixture = await openPostgresFixture(TTL, () => clock);
    try {
      const jobs = fixture.stores.jobs;
      const partial = partialFixture(600, 8043);
      await fixture.stores.users.create({ id: "usr_p", email: "partial@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      for (const id of ["job_partial", "job_stuck"]) {
        await jobs.createOrReuse({ id, key: id, language: "auto", platform: "public", ownerUserId: "usr_p" });
      }
      await jobs.update("job_partial", { status: "succeeded", result: partial, creditsCharged: 1 });
      await jobs.requeuePartial("job_partial");
      await jobs.update("job_partial", { status: "running" });
      await jobs.update("job_stuck", { status: "running" });

      clock += TTL.activeMs + 1;
      expect(await jobs.pruneExpired()).toBe(1);
      expect(await jobs.get("job_partial")).toMatchObject({ status: "succeeded", result: partial, creditsCharged: 1, expiresAt: clock + TTL.accountSucceededMs });
      clock += TTL.accountSucceededMs + 1;
      expect(await jobs.pruneExpired()).toBe(1);
    } finally {
      await fixture.close();
    }
  });

  it("gives such a partial back to the first reader, and renews jobs whose run is still under way", async () => {
    let clock = OCT_15;
    const fixture = await openPostgresFixture(TTL, () => clock);
    try {
      const jobs = fixture.stores.jobs;
      const partial = partialFixture(600, 8043);
      await fixture.stores.users.create({ id: "usr_p", email: "partial@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const input = (id: string, key = id) => ({ id, key, language: "auto", platform: "public", ownerUserId: "usr_p" });
      const back = { status: "succeeded", result: partial, creditsCharged: 1 };
      const readers: Record<string, (id: string) => Promise<unknown>> = {
        job_get: (id) => jobs.get(id),
        job_find: (id) => jobs.findReusable(id),
        job_create: async (id) => (await jobs.createOrReuse(input("job_other", id))).job,
        job_update: (id) => jobs.update(id, {}),
      };
      for (const id of [...Object.keys(readers), "job_list", "job_owned"]) {
        await jobs.createOrReuse(input(id));
        await jobs.update(id, { status: "succeeded", result: partial, creditsCharged: 1 });
        await jobs.requeuePartial(id);
      }
      await jobs.createOrReuse(input("job_first_run"));

      clock += TTL.activeMs + 1;
      for (const [id, read] of Object.entries(readers)) expect(await read(id)).toMatchObject({ id, ...back, expiresAt: clock + TTL.accountSucceededMs });
      expect(await jobs.pruneExpired(["job_owned", "job_first_run", "job_gone"])).toBe(0);
      expect(await jobs.get("job_owned")).toMatchObject({ status: "queued", expiresAt: clock + TTL.activeMs });
      expect((await jobs.get("job_first_run"))?.status).toBe("queued");

      clock += TTL.activeMs + 1;
      const listed = await jobs.listForUser("usr_p", { limit: 20, offset: 0 });
      expect(listed.find((job) => job.id === "job_owned")?.status).toBe("succeeded");
      expect(listed.some((job) => job.id === "job_first_run")).toBe(false);
    } finally {
      await fixture.close();
    }
  });

  it("stores results as JSON and returns them intact, with the title for the library", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const jobs = fixture.stores.jobs;
      await fixture.stores.users.create({ id: "usr_owner", email: "owner@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      await jobs.createOrReuse({ id: "job_done", key: "user:usr_owner|v|auto", language: "auto", platform: "public", ownerUserId: "usr_owner" });
      await jobs.update("job_done", { status: "succeeded", result: transcriptFixture(), creditsCharged: 1 });
      const stored = await jobs.get("job_done");
      expect(stored?.result).toEqual(transcriptFixture());
      expect(stored?.creditsCharged).toBe(1);
      const library = await jobs.listForUser("usr_owner", { limit: 10, offset: 0 });
      expect(library).toEqual([{ id: "job_done", status: "succeeded", platform: "public", title: "Demo", createdAt: OCT_15 }]);
    } finally {
      await fixture.close();
    }
  });

  it("lists only an owner's jobs and removes only finished ones", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const jobs = fixture.stores.jobs;
      await fixture.stores.users.create({ id: "usr_list", email: "list@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      await jobs.createOrReuse({ id: "job_queued", key: "a", language: "auto", platform: null, ownerUserId: "usr_list" });
      await jobs.createOrReuse({ id: "job_anon", key: "b", language: "auto", platform: null, ownerUserId: null });
      expect((await jobs.listForUser("usr_list", { limit: 10, offset: 0 })).map((item) => item.id)).toEqual(["job_queued"]);
      expect(await jobs.removeFinished("job_queued")).toBe(false);
      await jobs.update("job_queued", { status: "succeeded", result: null, creditsCharged: 1 });
      expect(await jobs.removeFinished("job_queued")).toBe(true);
      expect(await jobs.get("job_queued")).toBeUndefined();
    } finally {
      await fixture.close();
    }
  });

  it("counts job outcomes per day, outcome and client, and keeps them when the jobs are pruned", async () => {
    let clock = OCT_15;
    const fixture = await openPostgresFixture(TTL, () => clock);
    try {
      const { jobs, jobOutcomes } = fixture.stores;
      await jobs.createOrReuse({ id: "job_gone", key: "k-outcome", language: "auto", platform: null, ownerUserId: null });
      await jobs.update("job_gone", { status: "failed", failure: "blocked_bot_check" });
      await Promise.all(Array.from({ length: 10 }, () => jobOutcomes.record({ day: "2026-10-15", outcome: "blocked_bot_check", client: "web" })));
      await jobOutcomes.record({ day: "2026-10-15", outcome: "succeeded", client: "claude" });
      await jobOutcomes.record({ day: "2026-10-14", outcome: "succeeded", client: "web" });

      clock = OCT_15 + 10 * TTL.failedMs;
      expect(await jobs.pruneExpired()).toBe(1);
      expect(await jobOutcomes.listSince("2026-10-15")).toEqual([
        { day: "2026-10-15", outcome: "blocked_bot_check", client: "web", count: 10 },
        { day: "2026-10-15", outcome: "succeeded", client: "claude", count: 1 },
      ]);
      expect(await jobOutcomes.listSince("2026-10-01")).toHaveLength(3);

      // Failed calls share the table and never mix with the jobs.
      await Promise.all(Array.from({ length: 10 }, () => jobOutcomes.addFailedCalls({ day: "2026-10-15", reason: "blocked_bot_check", client: "chatgpt", count: 3 })));
      await jobOutcomes.addFailedCalls({ day: "2026-10-14", reason: "invalid_url", client: "claude", count: 1 });
      expect(await jobOutcomes.listSince("2026-10-01")).toHaveLength(3);
      expect(await jobOutcomes.listFailedCallsSince("2026-10-01")).toEqual([
        { day: "2026-10-14", reason: "invalid_url", client: "claude", count: 1 },
        { day: "2026-10-15", reason: "blocked_bot_check", client: "chatgpt", count: 30 },
      ]);
      expect(await jobOutcomes.listFailedCallsSince("2026-10-15")).toHaveLength(1);
    } finally {
      await fixture.close();
    }
  });

  it("holds one account per address, case-insensitively, and rejects unknown plans in the database", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const users = fixture.stores.users;
      await users.create({ id: "usr_one", email: "same@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      await expect(users.create({ id: "usr_two", email: "same@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 })).rejects.toBeInstanceOf(EmailTakenError);
      await expect(
        fixture.pool.query("INSERT INTO users (id, email, password_hash, plan, created_at) VALUES ('usr_bad', 'bad@example.test', 'x', 'enterprise', now())"),
      ).rejects.toThrow(/check constraint/);
    } finally {
      await fixture.close();
    }
  });

  it("maps users.is_operator: false for every created account, true only after a direct update, and safe to re-apply", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const users = fixture.stores.users;
      const created = await users.create({ id: "usr_op", email: "op@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      expect(created.isOperator).toBe(false);
      // A caller that smuggles the field past the type still gets an ordinary account: the INSERT does not name the column.
      const smuggled = { id: "usr_smuggle", email: "smuggle@example.test", passwordHash: "x", plan: "free" as const, createdAt: OCT_15, isOperator: true };
      expect((await users.create(smuggled)).isOperator).toBe(false);

      await fixture.pool.query("UPDATE users SET is_operator = true WHERE id = $1", ["usr_op"]);
      await users.setPlan("usr_op", "team");
      await users.addBonusCredits("usr_op", 5);
      expect(await users.findById("usr_op")).toMatchObject({ isOperator: true, plan: "team", bonusCredits: 5 });
      expect((await users.findByEmail("op@example.test"))?.isOperator).toBe(true);
      expect((await users.findById("usr_smuggle"))?.isOperator).toBe(false);

      const file = (await loadMigrations()).find((migration) => migration.name === "013_operator_flag.sql");
      if (file === undefined) throw new Error("migration missing");
      await fixture.pool.query(file.sql);
      expect((await users.findById("usr_op"))?.isOperator).toBe(true);
      await expect(fixture.pool.query("UPDATE users SET is_operator = NULL WHERE id = $1", ["usr_op"])).rejects.toThrow(/not-null/);
    } finally {
      await fixture.close();
    }
  });

  it("maps users.promo_unlimited: off for every created account, and safe to re-apply", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const { users, promos } = fixture.stores;
      const smuggled = { id: "usr_smuggle", email: "smuggle@example.test", passwordHash: "x", plan: "free" as const, createdAt: OCT_15, promoUnlimited: true };
      expect((await users.create(smuggled)).promoUnlimited).toBe(false);
      await users.create({ id: "usr_promo", email: "promo@example.test", passwordHash: "x", plan: "creator", createdAt: OCT_15 });
      expect(await promos.redeemUnlimited({ codeHash: CODE_A, userId: "usr_promo", maxAccounts: 5, now: OCT_15 })).toBe("granted");
      expect(await users.findById("usr_promo")).toMatchObject({ promoUnlimited: true, isOperator: false, plan: "creator" });
      const rows = await fixture.pool.query("SELECT code_hash, user_id, redeemed_at FROM promo_redemptions");
      expect(rows.rows).toEqual([{ code_hash: CODE_A, user_id: "usr_promo", redeemed_at: new Date(OCT_15) }]);

      const file = (await loadMigrations()).find((migration) => migration.name === "015_promo_codes.sql");
      if (file === undefined) throw new Error("migration missing");
      await fixture.pool.query(file.sql);
      expect((await users.findById("usr_promo"))?.promoUnlimited).toBe(true);
      expect((await users.findById("usr_smuggle"))?.promoUnlimited).toBe(false);
    } finally {
      await fixture.close();
    }
  });

  it("holds the promo cap when many accounts redeem at once, and counts each code on its own", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const { users, promos } = fixture.stores;
      const ids = Array.from({ length: 20 }, (_, index) => `usr_p${index}`);
      for (const id of ids) await users.create({ id, email: `${id}@example.test`, passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const results = await Promise.all(ids.map((userId) => promos.redeemUnlimited({ codeHash: CODE_A, userId, maxAccounts: 5, now: OCT_15 })));
      expect(results.filter((result) => result === "granted")).toHaveLength(5);
      expect(results.filter((result) => result === "full")).toHaveLength(15);
      const flagged = await fixture.pool.query("SELECT id FROM users WHERE promo_unlimited ORDER BY id");
      expect(flagged.rows.map((row: { id: string }) => row.id)).toEqual(ids.filter((_, index) => results[index] === "granted").sort());

      // One place and warm connections, many times over: without the lock two accounts read the same count.
      for (let round = 0; round < 10; round += 1) {
        const codeHash = `${round}`.repeat(64);
        const race = await Promise.all(ids.map((userId) => promos.redeemUnlimited({ codeHash, userId, maxAccounts: 1, now: OCT_15 })));
        expect(race.filter((result) => result === "granted")).toHaveLength(1);
      }
    } finally {
      await fixture.close();
    }
  });

  it("takes one place for an account that redeems many times at once, and frees it when the account is deleted", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const { users, promos } = fixture.stores;
      for (const id of ["usr_a", "usr_b"]) await users.create({ id, email: `${id}@example.test`, passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const redeem = (userId: string) => promos.redeemUnlimited({ codeHash: CODE_A, userId, maxAccounts: 1, now: OCT_15 });
      const results = await Promise.all(Array.from({ length: 10 }, () => redeem("usr_a")));
      expect(results.filter((result) => result === "granted")).toHaveLength(1);
      expect(results.filter((result) => result === "already")).toHaveLength(9);
      expect(await redeem("usr_b")).toBe("full");
      expect(await redeem("usr_missing")).toBe("unknown_user");
      expect(await users.delete("usr_a")).toBe(true);
      expect(await redeem("usr_b")).toBe("granted");
    } finally {
      await fixture.close();
    }
  });

  it("withdraws the promo from everybody with the SQL in the migration, and the same code does not bring it back", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      const { users, promos } = fixture.stores;
      for (const id of ["usr_a", "usr_b"]) {
        await users.create({ id, email: `${id}@example.test`, passwordHash: "x", plan: "free", createdAt: OCT_15 });
        await promos.redeemUnlimited({ codeHash: CODE_A, userId: id, maxAccounts: 5, now: OCT_15 });
      }
      const file = (await loadMigrations()).find((migration) => migration.name === "015_promo_codes.sql");
      const withdraw = /^-- {3}(UPDATE .*;)$/m.exec(file?.sql ?? "")?.[1];
      if (withdraw === undefined) throw new Error("the migration does not document the withdrawal");
      expect((await fixture.pool.query(withdraw)).rowCount).toBe(2);
      for (const id of ["usr_a", "usr_b"]) {
        expect((await users.findById(id))?.promoUnlimited).toBe(false);
        expect(await promos.redeemUnlimited({ codeHash: CODE_A, userId: id, maxAccounts: 5, now: OCT_15 })).toBe("withdrawn");
        expect((await users.findById(id))?.promoUnlimited).toBe(false);
      }
    } finally {
      await fixture.close();
    }
  });

  it("round-trips sessions and removes expired ones", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.stores.users.create({ id: "usr_s", email: "s@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const sessions = fixture.stores.sessions;
      await sessions.create({ tokenHash: "hash-1", userId: "usr_s", createdAt: OCT_15, lastSeenAt: OCT_15, expiresAt: OCT_15 + 1000 });
      expect(await sessions.find("hash-1")).toEqual({ tokenHash: "hash-1", userId: "usr_s", createdAt: OCT_15, lastSeenAt: OCT_15, expiresAt: OCT_15 + 1000 });
      await sessions.extend("hash-1", OCT_15 + 5, OCT_15 + 9999);
      expect((await sessions.find("hash-1"))?.expiresAt).toBe(OCT_15 + 9999);
      expect(await sessions.removeExpired(OCT_15 + 10_000)).toBe(1);
      expect(await sessions.find("hash-1")).toBeUndefined();
    } finally {
      await fixture.close();
    }
  });

  it("round-trips API keys, records last use, and removes a key only for its owner", async () => {
    const fixture = await openPostgresFixture(TTL, () => OCT_15);
    try {
      await fixture.stores.users.create({ id: "usr_k", email: "k@example.test", passwordHash: "x", plan: "free", createdAt: OCT_15 });
      const keys = fixture.stores.apiKeys;
      const id = `key_${randomUUID()}`;
      await keys.create({ id, userId: "usr_k", prefix: "msk_abcdefgh", keyHash: "hash-key", createdAt: OCT_15, lastUsedAt: null });
      expect(await keys.findByHash("hash-key")).toMatchObject({ id, userId: "usr_k", prefix: "msk_abcdefgh", lastUsedAt: null });
      await keys.markUsed(id, OCT_15 + 1);
      expect((await keys.listForUser("usr_k"))[0]?.lastUsedAt).toBe(OCT_15 + 1);
      expect(await keys.remove("usr_other", id)).toBe(false);
      expect(await keys.remove("usr_k", id)).toBe(true);
      expect(await keys.findByHash("hash-key")).toBeUndefined();
    } finally {
      await fixture.close();
    }
  });
});
