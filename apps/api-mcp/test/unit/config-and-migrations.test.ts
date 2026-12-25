import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { unlimitedPeriodKey } from "../../src/billing/period.js";
import { ConfigError, loadConfig } from "../../src/config.js";
import { loadMigrations, MIGRATIONS_DIR } from "../../src/db/migrate.js";

describe("M3 configuration", () => {
  it("has no database by default, so the in-memory stores run", () => {
    expect(loadConfig({}, "linux").databaseUrl).toBeUndefined();
  });

  it("accepts postgres:// and postgresql:// URLs", () => {
    expect(loadConfig({ DATABASE_URL: "postgres://u:p@localhost:5432/ms" }, "linux").databaseUrl).toBe("postgres://u:p@localhost:5432/ms");
    expect(loadConfig({ DATABASE_URL: "postgresql://u:p@localhost/ms" }, "linux").databaseUrl).toBe("postgresql://u:p@localhost/ms");
  });

  it("rejects other schemes and never echoes the connection string", () => {
    const secret = "mysql://admin:hunter2-secret@db.internal/ms";
    try {
      loadConfig({ DATABASE_URL: secret }, "linux");
      throw new Error("expected a ConfigError");
    } catch (error) {
      expect(error).toBeInstanceOf(ConfigError);
      expect((error as Error).message).toContain("DATABASE_URL");
      expect((error as Error).message).not.toContain("hunter2");
    }
  });

  it("keeps the OpenAI apps challenge unset until a URL-safe token is configured", () => {
    expect(loadConfig({}, "linux").openaiAppsChallenge).toBeUndefined();
    expect(loadConfig({ OPENAI_APPS_CHALLENGE: "abcDEF1234567890" }, "linux").openaiAppsChallenge).toBe("abcDEF1234567890");
  });

  it("rejects a malformed OpenAI apps challenge without echoing it", () => {
    const secret = "has space and hunter2";
    try {
      loadConfig({ OPENAI_APPS_CHALLENGE: secret }, "linux");
      throw new Error("expected a ConfigError");
    } catch (error) {
      expect(error).toBeInstanceOf(ConfigError);
      expect((error as Error).message).toContain("OPENAI_APPS_CHALLENGE");
      expect((error as Error).message).not.toContain("hunter2");
    }
  });

  it("leaves the admin stats token unset until a long enough value is configured", () => {
    expect(loadConfig({}, "linux").adminStatsToken).toBeUndefined();
    expect(loadConfig({ ADMIN_STATS_TOKEN: "0123456789abcdef" }, "linux").adminStatsToken).toBe("0123456789abcdef");
  });

  it("rejects a short admin stats token without echoing it", () => {
    const secret = "short-hunter2";
    try {
      loadConfig({ ADMIN_STATS_TOKEN: secret }, "linux");
      throw new Error("expected a ConfigError");
    } catch (error) {
      expect(error).toBeInstanceOf(ConfigError);
      expect((error as Error).message).toContain("ADMIN_STATS_TOKEN");
      expect((error as Error).message).not.toContain("hunter2");
    }
  });

  it("keeps the home relay off until a long enough RELAY_TOKEN is set, with its defaults", () => {
    expect(loadConfig({}, "linux").relay).toEqual({
      token: undefined,
      maxPerHour: 30,
      claimTimeoutMs: 20_000,
      resultTimeoutMs: 600_000,
      pollWaitMs: 25_000,
    });
    const token = "r".repeat(32);
    expect(loadConfig({ RELAY_TOKEN: token }, "linux").relay.token).toBe(token);
    const secret = "relay-hunter2-too-short";
    try {
      loadConfig({ RELAY_TOKEN: secret }, "linux");
      throw new Error("expected a ConfigError");
    } catch (error) {
      expect(error).toBeInstanceOf(ConfigError);
      expect((error as Error).message).toContain("RELAY_TOKEN");
      expect((error as Error).message).not.toContain("hunter2");
    }
    expect(() => loadConfig({ RELAY_MAX_PER_HOUR: "0" }, "linux")).toThrow(ConfigError);
  });

  it("adds the Secure flag to cookies only for an https public URL", () => {
    expect(loadConfig({ PUBLIC_BASE_URL: "https://api.mutescroll.xyz" }, "linux").secureCookies).toBe(true);
    expect(loadConfig({ PUBLIC_BASE_URL: "http://localhost:8080" }, "linux").secureCookies).toBe(false);
  });

  it("sets the account defaults from the PRD: 30-day sessions, 7-day library, per-IP auth limits", () => {
    const config = loadConfig({}, "linux");
    expect(config.sessionTtlMs).toBe(30 * 24 * 60 * 60 * 1000);
    expect(config.jobTtl.accountSucceededMs).toBe(7 * 24 * 60 * 60 * 1000);
    expect(config.signupsPerIpPerHour).toBe(5);
    expect(config.loginsPerIpPerMinute).toBe(10);
    expect(config.accountRequestsPerMinute).toBe(30);
    expect(config.jsonMaxBodyBytes).toBe(16 * 1024);
  });

  it.each([
    [{ SESSION_TTL_DAYS: "0" }, "SESSION_TTL_DAYS"],
    [{ AUTH_SIGNUPS_PER_IP_PER_HOUR: "x" }, "AUTH_SIGNUPS_PER_IP_PER_HOUR"],
    [{ ACCOUNT_JOB_TTL_DAYS: "9999" }, "ACCOUNT_JOB_TTL_DAYS"],
  ])("rejects out-of-range %j and names the key", (env, key) => {
    expect(() => loadConfig(env, "linux")).toThrow(key);
  });
});

describe("migration files", () => {
  it("finds the schema in apps/api-mcp/migrations, sorted and checksummed", async () => {
    const migrations = await loadMigrations();
    expect(migrations.map((migration) => migration.name)).toEqual([
      "001_init.sql",
      "002_billing_events.sql",
      "003_oauth.sql",
      "004_billing_links.sql",
      "005_auth_mail.sql",
      "006_oauth_grant_created.sql",
      "007_external_identities.sql",
      "008_account_addons.sql",
      "009_billing_interval.sql",
      "010_attribution.sql",
      "011_job_client.sql",
      "012_job_outcomes.sql",
      "013_operator_flag.sql",
      "014_teams.sql",
      "015_promo_codes.sql",
      "016_billing_event_order.sql",
    ]);
    const [first] = migrations;
    const onDisk = await readFile(join(MIGRATIONS_DIR, "001_init.sql"), "utf8");
    expect(first?.sql).toBe(onDisk);
    expect(first?.checksum).toBe(createHash("sha256").update(onDisk, "utf8").digest("hex"));
    expect(first?.sql).toContain("CREATE TABLE credit_ledger");
    expect(migrations[1]?.sql).toContain("CREATE TABLE billing_events");
    expect(migrations[2]?.sql).toContain("CREATE TABLE oauth_clients");
    expect(migrations[3]?.sql).toContain("CREATE TABLE billing_links");
    expect(migrations[4]?.sql).toContain("CREATE TABLE auth_tokens");
    expect(migrations[5]?.sql).toContain("oauth_grants");
    expect(migrations[6]?.sql).toContain("CREATE TABLE external_identities");
    expect(migrations[7]?.sql).toContain("bonus_credits");
    expect(migrations[8]?.sql).toContain("billing_interval");
    expect(migrations[9]?.sql).toContain("user_attribution");
    const jobClient = migrations.find((migration) => migration.name === "011_job_client.sql");
    expect(jobClient?.sql).toContain("mcp_client_sessions");
    expect(jobClient?.sql).not.toContain("inet");
    // Additive only: one new table, and no statement that changes or removes an existing one.
    const jobOutcomes = migrations.find((migration) => migration.name === "012_job_outcomes.sql");
    expect(jobOutcomes?.sql).toContain("CREATE TABLE IF NOT EXISTS job_outcome_counts");
    expect(jobOutcomes?.sql).not.toMatch(/\b(ALTER|DROP|DELETE|TRUNCATE)\b/);
  });

  it("adds the operator flag additively: off by default, and nothing is dropped or rewritten", async () => {
    const migrations = await loadMigrations();
    const operator = migrations.find((migration) => migration.name === "013_operator_flag.sql");
    const statements = (operator?.sql ?? "")
      .split("\n")
      .filter((line) => !line.trim().startsWith("--"))
      .join(" ")
      .replace(/\s+/g, " ")
      .trim();
    expect(statements).toBe("ALTER TABLE users ADD COLUMN IF NOT EXISTS is_operator BOOLEAN NOT NULL DEFAULT FALSE;");
  });

  it("adds teams additively: new tables and one nullable job column, and nothing is dropped or rewritten", async () => {
    const migrations = await loadMigrations();
    const teams = migrations.find((migration) => migration.name === "014_teams.sql");
    const statements = (teams?.sql ?? "")
      .split("\n")
      .filter((line) => !line.trim().startsWith("--"))
      .join(" ")
      // A foreign key's ON DELETE rule is not a DELETE statement.
      .replace(/ON DELETE (CASCADE|SET NULL)/g, "");
    expect(statements).toContain("CREATE TABLE IF NOT EXISTS team_members");
    expect(statements).toContain("CREATE TABLE IF NOT EXISTS team_invites");
    expect(statements).toContain("ADD COLUMN IF NOT EXISTS team_owner_id");
    expect(statements).not.toMatch(/\b(DROP|DELETE|TRUNCATE|UPDATE|RENAME)\b/);
    expect(statements).not.toMatch(/ALTER TABLE (?!jobs\s+ADD COLUMN IF NOT EXISTS)/);
    expect(statements.match(/CREATE (TABLE|INDEX) (?!IF NOT EXISTS)/g)).toBeNull();
  });

  it("adds promo codes additively: one flag that is off by default, one new table, a wider period check, and the withdrawal is a comment", async () => {
    const promo = (await loadMigrations()).find((migration) => migration.name === "015_promo_codes.sql");
    const lines = (promo?.sql ?? "").split("\n");
    const statements = lines
      .filter((line) => !line.trim().startsWith("--"))
      .join(" ")
      .replace(/ON DELETE CASCADE/g, "");
    expect(statements).toMatch(/ALTER TABLE users\s+ADD COLUMN IF NOT EXISTS promo_unlimited BOOLEAN NOT NULL DEFAULT FALSE;/);
    expect(statements).toContain("CREATE TABLE IF NOT EXISTS promo_redemptions");
    // The only drop is the ledger's period check, put back at once with one more accepted form.
    const swap = /ALTER TABLE credit_ledger DROP CONSTRAINT IF EXISTS credit_ledger_period_check;\s+ALTER TABLE credit_ledger\s+ADD CONSTRAINT credit_ledger_period_check CHECK \(period ~ '(.+?)'\);/;
    const pattern = new RegExp(swap.exec(statements)?.[1] ?? "(?!)");
    for (const period of ["2026-10", unlimitedPeriodKey(Date.UTC(2026, 9, 15))]) expect(period).toMatch(pattern);
    for (const period of ["2026-1", "2026-10:", "2026-10:other"]) expect(period).not.toMatch(pattern);
    expect(statements.replace(swap, "")).not.toMatch(/\b(DROP|DELETE|TRUNCATE|UPDATE|RENAME)\b/);
    expect(statements.match(/CREATE (TABLE|INDEX) (?!IF NOT EXISTS)/g)).toBeNull();
    expect(lines).toContain("--   UPDATE users SET promo_unlimited = FALSE WHERE promo_unlimited;");
  });

  it("adds the event order additively: one nullable column, and one more accepted kind of grant", async () => {
    const order = (await loadMigrations()).find((migration) => migration.name === "016_billing_event_order.sql");
    const statements = (order?.sql ?? "")
      .split("\n")
      .filter((line) => !line.trim().startsWith("--"))
      .join(" ")
      .replace(/\s+/g, " ")
      .trim();
    expect(statements).toBe(
      "ALTER TABLE users ADD COLUMN IF NOT EXISTS plan_event_at timestamptz; " +
        "ALTER TABLE billing_grants DROP CONSTRAINT IF EXISTS billing_grants_kind_check; " +
        "ALTER TABLE billing_grants ADD CONSTRAINT billing_grants_kind_check CHECK (kind IN ('pack', 'seat', 'seat_ended'));",
    );
  });

  describe("with a scratch directory", () => {
    let dir: string;
    beforeEach(async () => {
      dir = await mkdtemp(join(tmpdir(), "ms-migrations-"));
    });
    afterEach(async () => {
      await rm(dir, { recursive: true, force: true });
    });

    it("ignores files that do not match NNN_name.sql and sorts the rest by name", async () => {
      await writeFile(join(dir, "010_later.sql"), "SELECT 1;");
      await writeFile(join(dir, "002_second.sql"), "SELECT 2;");
      await writeFile(join(dir, "notes.txt"), "not a migration");
      await writeFile(join(dir, "Bad-Name.sql"), "SELECT 0;");
      const migrations = await loadMigrations(dir);
      expect(migrations.map((migration) => migration.name)).toEqual(["002_second.sql", "010_later.sql"]);
    });
  });
});
