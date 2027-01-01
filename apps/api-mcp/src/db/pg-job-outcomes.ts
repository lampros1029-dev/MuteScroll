import type { Pool } from "pg";

import {
  FAILED_CALL_PREFIX,
  failedCallRows,
  jobRows,
  type FailedCallCount,
  type JobOutcomeCount,
  type JobOutcomeKey,
  type JobOutcomeStore,
} from "../jobs/job-outcomes.js";

interface OutcomeRow {
  readonly day: string;
  readonly outcome: string;
  readonly client: string;
  readonly count: number;
}

export class PgJobOutcomeStore implements JobOutcomeStore {
  constructor(private readonly pool: Pool) {}

  async record(key: JobOutcomeKey): Promise<void> {
    await this.add(key.day, key.outcome, key.client, 1);
  }

  async listSince(sinceDay: string): Promise<JobOutcomeCount[]> {
    return jobRows(await this.rowsSince(sinceDay));
  }

  async addFailedCalls(row: FailedCallCount): Promise<void> {
    await this.add(row.day, `${FAILED_CALL_PREFIX}${row.reason}`, row.client, row.count);
  }

  async listFailedCallsSince(sinceDay: string): Promise<FailedCallCount[]> {
    return failedCallRows(await this.rowsSince(sinceDay));
  }

  private async add(day: string, outcome: string, client: string, count: number): Promise<void> {
    await this.pool.query(
      `INSERT INTO job_outcome_counts (day, outcome, client, count)
       VALUES ($1::date, $2, $3, $4)
       ON CONFLICT (day, outcome, client) DO UPDATE
         SET count = job_outcome_counts.count + EXCLUDED.count`,
      [day, outcome, client, count],
    );
  }

  private async rowsSince(sinceDay: string): Promise<JobOutcomeCount[]> {
    const result = await this.pool.query<OutcomeRow>(
      `SELECT to_char(day, 'YYYY-MM-DD') AS day, outcome, client, count
         FROM job_outcome_counts
        WHERE day >= $1::date
        ORDER BY 1, 2, 3`,
      [sinceDay],
    );
    return result.rows.map((row) => ({ day: row.day, outcome: row.outcome, client: row.client, count: Number(row.count) }));
  }
}
