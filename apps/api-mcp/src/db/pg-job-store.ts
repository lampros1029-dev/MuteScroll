import type { Pool, PoolClient } from "pg";

import { jobClientFrom } from "../jobs/client.js";
import { LiveJobConflictError, type CreateOrReuseResult, type JobClientFact, type JobStore, type PageRequest } from "../jobs/job-store.js";
import { ttlMsFor } from "../jobs/ttl.js";
import type { Job, JobPatch, JobSource, JobStatus, JobSummary, JobTtls, NewJob } from "../jobs/types.js";
import { isWorkerErrorCode } from "../worker/errors.js";
import type { WorkerTranscript } from "../worker/transcript-schema.js";
import { isUniqueViolation, withTransaction } from "./pool.js";

interface JobRow {
  readonly id: string;
  readonly dedupe_key: string;
  readonly owner_user_id: string | null;
  readonly team_owner_id: string | null;
  readonly status: string;
  readonly language: string;
  readonly platform: string | null;
  readonly failure: string | null;
  readonly result: WorkerTranscript | null;
  readonly credits_charged: number;
  readonly created_at: Date;
  readonly updated_at: Date;
  readonly expires_at: Date;
  readonly source: string | null;
  readonly client_name: string | null;
  readonly client_version: string | null;
  readonly oauth_client_id: string | null;
  readonly user_agent: string | null;
}

interface SummaryRow {
  readonly id: string;
  readonly status: string;
  readonly platform: string | null;
  readonly title: string | null;
  readonly created_at: Date;
}

export interface PgJobStoreOptions {
  readonly pool: Pool;
  readonly ttl: JobTtls;
  readonly now: () => number;
}

const CREATE_ATTEMPTS = 3;

/** Postgres job store. Dedupe relies on the partial unique index `jobs_live_dedupe_key_idx`. */
export class PgJobStore implements JobStore {
  constructor(private readonly options: PgJobStoreOptions) {}

  async createOrReuse(input: NewJob): Promise<CreateOrReuseResult> {
    const now = this.options.now();
    for (let attempt = 1; attempt <= CREATE_ATTEMPTS; attempt += 1) {
      const outcome = await withTransaction(this.options.pool, async (client) => {
        await restorePartials(client, now, this.options.ttl, "dedupe_key", input.key);
        // An expired row must not block a fresh job for the same key.
        await client.query("DELETE FROM jobs WHERE dedupe_key = $1 AND expires_at <= $2", [input.key, at(now)]);
        const clientInfo = jobClientFrom(input.client);
        const inserted = await client.query<JobRow>(
          `INSERT INTO jobs (id, dedupe_key, owner_user_id, status, language, platform, credits_charged, created_at, updated_at, expires_at, source, client_name, client_version, oauth_client_id, user_agent, team_owner_id)
           VALUES ($1, $2, $3, 'queued', $4, $5, 0, $6, $6, $7, $8, $9, $10, $11, $12, $13)
           ON CONFLICT (dedupe_key) WHERE status <> 'failed' DO NOTHING
           RETURNING *`,
          [
            input.id,
            input.key,
            input.ownerUserId,
            input.language,
            input.platform,
            at(now),
            at(now + ttlMsFor("queued", input.ownerUserId, this.options.ttl)),
            clientInfo.source,
            clientInfo.clientName,
            clientInfo.clientVersion,
            clientInfo.oauthClientId,
            clientInfo.userAgent,
            input.teamOwnerId ?? null,
          ],
        );
        const created = inserted.rows[0];
        if (created !== undefined) return { job: toJob(created), created: true };
        const live = await client.query<JobRow>(
          "SELECT * FROM jobs WHERE dedupe_key = $1 AND status <> 'failed' AND expires_at > $2 ORDER BY created_at DESC LIMIT 1",
          [input.key, at(now)],
        );
        const existing = live.rows[0];
        return existing === undefined ? undefined : { job: toJob(existing), created: false };
      });
      if (outcome !== undefined) return outcome;
    }
    throw new Error("createOrReuse could not settle on a job for the dedupe key");
  }

  async get(id: string): Promise<Job | undefined> {
    return selectLive(this.options.pool, this.options.now(), this.options.ttl, "id", id);
  }

  async update(id: string, patch: JobPatch): Promise<Job | undefined> {
    const now = this.options.now();
    return withTransaction(this.options.pool, async (client) => {
      const current = await lockLive(client, id, now, this.options.ttl);
      return current === undefined ? undefined : writeJob(client, current, patch, now, this.options.ttl);
    });
  }

  async requeueFailed(id: string): Promise<Job | undefined> {
    const now = this.options.now();
    return withTransaction(this.options.pool, async (client) => {
      const current = await lockLive(client, id, now, this.options.ttl);
      if (current === undefined || current.status !== "failed") return undefined;
      try {
        return await writeJob(client, current, { status: "queued", failure: null }, now, this.options.ttl);
      } catch (error) {
        if (isUniqueViolation(error)) throw new LiveJobConflictError();
        throw error;
      }
    });
  }

  async requeuePartial(id: string, seenSeconds?: number): Promise<Job | undefined> {
    const now = this.options.now();
    return withTransaction(this.options.pool, async (client) => {
      // The row lock makes a second caller wait, then see the job already queued.
      const current = await lockLive(client, id, now, this.options.ttl);
      const transcribed = current?.result?.transcribed_seconds;
      if (current === undefined || current.status !== "succeeded" || typeof transcribed !== "number") return undefined;
      if (seenSeconds !== undefined && seenSeconds !== transcribed) return undefined;
      return writeJob(client, current, { status: "queued", failure: null }, now, this.options.ttl);
    });
  }

  async findReusable(key: string): Promise<Job | undefined> {
    return selectLive(this.options.pool, this.options.now(), this.options.ttl, "dedupe_key", key, "AND status <> 'failed' ORDER BY created_at DESC LIMIT 1");
  }

  async listForUser(userId: string, page: PageRequest, teamOwnerId: string | null = null): Promise<JobSummary[]> {
    const now = this.options.now();
    await restorePartials(this.options.pool, now, this.options.ttl, "owner_user_id", userId);
    if (teamOwnerId !== null) await restorePartials(this.options.pool, now, this.options.ttl, "team_owner_id", teamOwnerId);
    const result = await this.options.pool.query<SummaryRow>(
      `SELECT id, status, platform, created_at, result -> 'source' ->> 'title' AS title
         FROM jobs
        WHERE (owner_user_id = $1 OR ($5::text IS NOT NULL AND team_owner_id = $5)) AND expires_at > $2
        ORDER BY created_at DESC, id DESC
        LIMIT $3 OFFSET $4`,
      [userId, at(now), page.limit, page.offset, teamOwnerId],
    );
    return result.rows.map((row) => ({
      id: row.id,
      status: row.status as JobStatus,
      platform: row.platform,
      title: row.title,
      createdAt: row.created_at.getTime(),
    }));
  }

  async removeFinished(id: string): Promise<boolean> {
    const result = await this.options.pool.query("DELETE FROM jobs WHERE id = $1 AND status IN ('succeeded', 'failed')", [id]);
    return (result.rowCount ?? 0) > 0;
  }

  async removeForUser(userId: string): Promise<void> {
    await this.options.pool.query("DELETE FROM jobs WHERE owner_user_id = $1", [userId]);
  }

  async listClientFacts(): Promise<JobClientFact[]> {
    const result = await this.options.pool.query<JobRow & { day: string; count: number }>(
      `SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS day,
              source, client_name, client_version, oauth_client_id, user_agent,
              count(*)::int AS count
         FROM jobs
        GROUP BY 1, 2, 3, 4, 5, 6
        ORDER BY 1`,
    );
    return result.rows.map((row) => ({
      day: row.day,
      count: Number(row.count),
      client: {
        source: jobSource(row.source),
        clientName: row.client_name,
        clientVersion: row.client_version,
        oauthClientId: row.oauth_client_id,
        userAgent: row.user_agent,
      },
    }));
  }

  async pruneExpired(owned: readonly string[] = []): Promise<number> {
    const now = this.options.now();
    if (owned.length > 0) {
      await this.options.pool.query("UPDATE jobs SET expires_at = $2 WHERE id = ANY($1::text[]) AND status IN ('queued', 'running')", [
        owned,
        at(now + this.options.ttl.activeMs),
      ]);
    }
    await restorePartials(this.options.pool, now, this.options.ttl);
    const result = await this.options.pool.query("DELETE FROM jobs WHERE expires_at <= $1", [at(now)]);
    return result.rowCount ?? 0;
  }
}

function at(epochMs: number): Date {
  return new Date(epochMs);
}

/** Puts expired partial transcripts whose continued run never ended back to succeeded: the matching ones, or all. */
async function restorePartials(
  db: Pool | PoolClient,
  now: number,
  ttl: JobTtls,
  column?: "id" | "dedupe_key" | "owner_user_id" | "team_owner_id",
  value?: string,
): Promise<void> {
  // Only accounts continue a partial, so these rows always have an owner.
  await db.query(
    `UPDATE jobs
        SET status = 'succeeded', failure = NULL, updated_at = $1, expires_at = $2
      WHERE expires_at <= $1
        AND status IN ('queued', 'running')
        AND owner_user_id IS NOT NULL
        AND jsonb_typeof(result -> 'transcribed_seconds') = 'number'
        ${column === undefined ? "" : `AND ${column} = $3`}`,
    [at(now), at(now + ttl.accountSucceededMs), ...(column === undefined ? [] : [value])],
  );
}

/** Reads one live job. The second read finds a row that this call, or another at the same time, has just restored. */
async function selectLive(db: Pool | PoolClient, now: number, ttl: JobTtls, column: "id" | "dedupe_key", value: string, rest = ""): Promise<Job | undefined> {
  const select = async (): Promise<JobRow | undefined> =>
    (await db.query<JobRow>(`SELECT * FROM jobs WHERE ${column} = $1 AND expires_at > $2 ${rest}`, [value, at(now)])).rows[0];
  let row = await select();
  if (row === undefined) {
    await restorePartials(db, now, ttl, column, value);
    row = await select();
  }
  return row === undefined ? undefined : toJob(row);
}

function lockLive(client: PoolClient, id: string, now: number, ttl: JobTtls): Promise<Job | undefined> {
  return selectLive(client, now, ttl, "id", id, "FOR UPDATE");
}

async function writeJob(client: PoolClient, current: Job, patch: JobPatch, now: number, ttl: JobTtls): Promise<Job> {
  const status = patch.status ?? current.status;
  const resultJson = patch.result === undefined || patch.result === null ? null : JSON.stringify(patch.result);
  const result = await client.query<JobRow>(
    `UPDATE jobs
        SET status = $2,
            result = CASE WHEN $3::boolean THEN $4::jsonb ELSE result END,
            failure = CASE WHEN $5::boolean THEN $6::text ELSE failure END,
            credits_charged = $7,
            updated_at = $8,
            expires_at = $9
      WHERE id = $1
      RETURNING *`,
    [
      current.id,
      status,
      patch.result !== undefined,
      resultJson,
      patch.failure !== undefined,
      patch.failure ?? null,
      patch.creditsCharged ?? current.creditsCharged,
      at(now),
      at(now + ttlMsFor(status, current.ownerUserId, ttl)),
    ],
  );
  const row = result.rows[0];
  if (row === undefined) throw new Error("job vanished during update");
  return toJob(row);
}

function toJob(row: JobRow): Job {
  return {
    id: row.id,
    key: row.dedupe_key,
    status: row.status as JobStatus,
    language: row.language,
    platform: row.platform,
    ownerUserId: row.owner_user_id,
    teamOwnerId: row.team_owner_id ?? null,
    result: row.result,
    failure: row.failure !== null && isWorkerErrorCode(row.failure) ? row.failure : null,
    creditsCharged: row.credits_charged,
    createdAt: row.created_at.getTime(),
    updatedAt: row.updated_at.getTime(),
    expiresAt: row.expires_at.getTime(),
    client: {
      source: jobSource(row.source),
      clientName: row.client_name,
      clientVersion: row.client_version,
      oauthClientId: row.oauth_client_id,
      userAgent: row.user_agent,
    },
  };
}

function jobSource(value: string | null): JobSource | null {
  switch (value) {
    case "web":
    case "rest":
    case "mcp":
      return value;
    default:
      return null;
  }
}
