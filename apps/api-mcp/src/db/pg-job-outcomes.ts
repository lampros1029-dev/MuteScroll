import type { Pool } from "pg";

import type { JobOutcomeCount, JobOutcomeKey, JobOutcomeStore } from "../jobs/job-outcomes.js";

interface OutcomeRow {
  readonly day: string;
  readonly outcome: string;
  readonly client: string;
  readonly count: number;
}

export class PgJobOutcomeStore implements JobOutcomeStore {
  constructor(private readonly pool: Pool) {}

  async record(key: JobOutcomeKey): Promise<void> {
    await this.pool.query(
      `INSERT INTO job_outcome_counts (day, outcome, client, count)
       VALUES ($1::date, $2, $3, 1)
       ON CONFLICT (day, outcome, client) DO UPDATE
         SET count = job_outcome_counts.count + 1`,
      [key.day, key.outcome, key.client],
    );
  }

  async listSince(sinceDay: string): Promise<JobOutcomeCount[]> {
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
