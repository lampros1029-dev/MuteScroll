import type { Pool, PoolClient } from "pg";

import { insertPurchase } from "../attribution/pg-attribution.js";
import type { Purchase } from "../attribution/types.js";
import { isOutdated, type BillingEventLog, type PlanUpdate, type PlanUpdateResult } from "../billing/event-log.js";
import { withTransaction } from "./pool.js";

/** Postgres log of Paddle event ids and scheduled downgrades. Survives a restart. */
export class PgBillingEventLog implements BillingEventLog {
  constructor(private readonly pool: Pool) {}

  async has(eventId: string): Promise<boolean> {
    const result = await this.pool.query("SELECT 1 FROM billing_events WHERE event_id = $1", [eventId]);
    return result.rows.length > 0;
  }

  async claim(eventId: string, now: number, purchase: Purchase | null = null): Promise<boolean> {
    if (purchase === null) return insertEvent(this.pool, eventId, now);
    return withTransaction(this.pool, async (client) => {
      if (!(await insertEvent(client, eventId, now))) return false;
      await insertPurchase(client, purchase, now);
      return true;
    });
  }

  async applyPlan(eventId: string, userId: string, update: PlanUpdate, now: number): Promise<PlanUpdateResult> {
    return withTransaction(this.pool, async (client) => {
      // Locks the user first, like every other billing write, so an older and a newer event take turns.
      const user = await client.query<{ plan_event_at: Date | null }>("SELECT plan_event_at FROM users WHERE id = $1 FOR UPDATE", [userId]);
      if (!(await insertEvent(client, eventId, now))) return "duplicate";
      if (isOutdated(update, user.rows[0]?.plan_event_at?.getTime() ?? null)) return "outdated";
      if (update.occurredAt !== null) await client.query("UPDATE users SET plan_event_at = $2 WHERE id = $1", [userId, new Date(update.occurredAt)]);
      if (update.plan !== undefined) await client.query("UPDATE users SET plan = $2 WHERE id = $1", [userId, update.plan]);
      if (update.interval !== undefined) await client.query("UPDATE users SET billing_interval = $2 WHERE id = $1", [userId, update.interval]);
      if (update.freeAt === null) {
        await deleteSchedule(client, userId);
      } else {
        await client.query(
          `INSERT INTO billing_downgrades (user_id, effective_at) VALUES ($1, $2)
           ON CONFLICT (user_id) DO UPDATE SET effective_at = EXCLUDED.effective_at`,
          [userId, new Date(update.freeAt)],
        );
      }
      return "applied";
    });
  }

  async clearSchedule(userId: string): Promise<void> {
    await deleteSchedule(this.pool, userId);
  }

  async dueFree(now: number): Promise<readonly string[]> {
    const result = await this.pool.query<{ user_id: string }>(
      "SELECT user_id FROM billing_downgrades WHERE effective_at <= $1 ORDER BY user_id",
      [new Date(now)],
    );
    return result.rows.map((row) => row.user_id);
  }
}

/** False when the event id is already recorded. */
async function insertEvent(db: Pool | PoolClient, eventId: string, now: number): Promise<boolean> {
  const result = await db.query("INSERT INTO billing_events (event_id, received_at) VALUES ($1, $2) ON CONFLICT (event_id) DO NOTHING", [
    eventId,
    new Date(now),
  ]);
  return (result.rowCount ?? 0) > 0;
}

async function deleteSchedule(db: Pool | PoolClient, userId: string): Promise<void> {
  await db.query("DELETE FROM billing_downgrades WHERE user_id = $1", [userId]);
}
