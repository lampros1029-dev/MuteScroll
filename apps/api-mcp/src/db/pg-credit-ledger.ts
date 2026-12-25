import type { Pool, PoolClient } from "pg";

import {
  chargeKey,
  creditsLeft,
  packKey,
  PACK_PERIOD,
  releaseKey,
  reserveKey,
  splitCharge,
  type CreditBalance,
  type CreditLedger,
  type ReserveInput,
  type SettleInput,
} from "../billing/credit-ledger.js";
import { withTransaction } from "./pool.js";

const BALANCE_SQL = `SELECT COALESCE(SUM(credits) FILTER (WHERE kind = 'charge'), 0) AS charged,
                            COALESCE(SUM(CASE kind WHEN 'reserve' THEN credits WHEN 'release' THEN -credits END), 0) AS held,
                            (SELECT bonus_credits FROM users WHERE id = $1) AS pack
                       FROM credit_ledger
                      WHERE user_id = $1 AND period = $2`;

interface BalanceRow {
  readonly charged: string;
  readonly held: string;
  /** Null once the account is deleted. */
  readonly pack: number | string | null;
}

/**
 * Postgres credit ledger. Reserving and settling lock the user's row, so for one account they happen one
 * after the other, and the pack balance on that row changes together with the ledger. Every ledger write
 * is `ON CONFLICT DO NOTHING` on its key.
 */
export class PgCreditLedger implements CreditLedger {
  constructor(private readonly pool: Pool) {}

  async reserve(input: ReserveInput): Promise<{ readonly ok: boolean }> {
    return withTransaction(this.pool, async (client) => {
      if (!(await lockUser(client, input.userId))) throw new Error("reserve: unknown user");
      const existing = await client.query("SELECT 1 FROM credit_ledger WHERE idempotency_key = $1", [reserveKey(input.runKey)]);
      if ((existing.rowCount ?? 0) > 0) return { ok: true };
      if (input.credits > creditsLeft(input.allowance, await balanceIn(client, input.userId, input.period))) return { ok: false };
      await insertEntry(client, {
        key: reserveKey(input.runKey),
        userId: input.userId,
        jobId: input.jobId,
        period: input.period,
        kind: "reserve",
        credits: input.credits,
        now: input.now,
      });
      return { ok: true };
    });
  }

  async settle(input: SettleInput): Promise<number> {
    const run = { userId: input.userId, jobId: input.jobId, period: input.period, now: input.now };
    return withTransaction(this.pool, async (client) => {
      // A deleted account has no row to lock and no pack; its run is still released and recorded.
      await lockUser(client, input.userId);
      await insertEntry(client, { ...run, key: releaseKey(input.runKey), kind: "release", credits: input.reserved });
      const settled = await client.query<{ readonly credits: number }>("SELECT credits FROM credit_ledger WHERE idempotency_key IN ($1, $2)", [
        chargeKey(input.runKey),
        packKey(input.runKey),
      ]);
      if (settled.rows.length > 0) return settled.rows.reduce((total, row) => total + Number(row.credits), 0);
      const { plan, pack } =
        input.allowance === undefined
          ? { plan: input.charged, pack: 0 }
          : splitCharge(input.charged, input.allowance, await balanceIn(client, input.userId, input.period));
      if (plan > 0) await insertEntry(client, { ...run, key: chargeKey(input.runKey), kind: "charge", credits: plan });
      if (pack > 0) {
        await insertEntry(client, { ...run, key: packKey(input.runKey), period: PACK_PERIOD, kind: "charge", credits: pack });
        await client.query("UPDATE users SET bonus_credits = bonus_credits - $2 WHERE id = $1", [input.userId, pack]);
      }
      return plan + pack;
    });
  }

  async releaseStaleHolds(cutoff: number, now: number): Promise<number> {
    // `substr(key, 9)` strips the 'reserve:' prefix, so the release key matches what settle would write.
    const result = await this.pool.query(
      `INSERT INTO credit_ledger (idempotency_key, user_id, job_id, kind, credits, period, created_at)
       SELECT 'release:' || substr(hold.idempotency_key, 9), hold.user_id, hold.job_id, 'release', hold.credits, hold.period, $2::timestamptz
         FROM credit_ledger AS hold
        WHERE hold.kind = 'reserve'
          AND hold.created_at <= $1::timestamptz
          AND NOT EXISTS (
            SELECT 1 FROM credit_ledger AS done
             WHERE done.idempotency_key = 'release:' || substr(hold.idempotency_key, 9)
          )
       ON CONFLICT (idempotency_key) DO NOTHING`,
      [new Date(cutoff), new Date(now)],
    );
    return result.rowCount ?? 0;
  }

  async used(userId: string, period: string): Promise<number> {
    const { charged, held } = await balanceIn(this.pool, userId, period);
    return charged + held;
  }

  balance(userId: string, period: string): Promise<CreditBalance> {
    return balanceIn(this.pool, userId, period);
  }
}

interface EntryInput {
  readonly key: string;
  readonly userId: string;
  readonly jobId: string;
  readonly period: string;
  readonly kind: "reserve" | "release" | "charge";
  readonly credits: number;
  readonly now: number;
}

async function lockUser(client: PoolClient, userId: string): Promise<boolean> {
  const locked = await client.query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE", [userId]);
  return (locked.rowCount ?? 0) > 0;
}

async function balanceIn(db: Pool | PoolClient, userId: string, period: string): Promise<CreditBalance> {
  const result = await db.query<BalanceRow>(BALANCE_SQL, [userId, period]);
  const row = result.rows[0];
  return { charged: Number(row?.charged ?? 0), held: Number(row?.held ?? 0), pack: Math.max(0, Number(row?.pack ?? 0)) };
}

async function insertEntry(client: PoolClient, entry: EntryInput): Promise<void> {
  await client.query(
    `INSERT INTO credit_ledger (idempotency_key, user_id, job_id, kind, credits, period, created_at)
     VALUES ($1, $2, $3, $4, $5, $6, $7)
     ON CONFLICT (idempotency_key) DO NOTHING`,
    [entry.key, entry.userId, entry.jobId, entry.kind, entry.credits, entry.period, new Date(entry.now)],
  );
}
