import type { Pool } from "pg";

import type { PromoStore, RedeemUnlimitedInput, RedeemUnlimitedResult } from "../accounts/promo-store.js";
import { withTransaction } from "./pool.js";

/** First key of the advisory lock pair. The second is a hash of the code, so codes do not block each other. */
const PROMO_LOCK_KEY = 727_300_002;

export class PgPromoStore implements PromoStore {
  constructor(private readonly pool: Pool) {}

  async redeemUnlimited(input: RedeemUnlimitedInput): Promise<RedeemUnlimitedResult> {
    return withTransaction(this.pool, async (client) => {
      // Redemptions of one code run one at a time, so the count below cannot be passed by two accounts
      // together. The lock is held until COMMIT.
      await client.query("SELECT pg_advisory_xact_lock($1::int, hashtext($2))", [PROMO_LOCK_KEY, input.codeHash]);
      const user = await client.query<{ promo_unlimited: boolean }>("SELECT promo_unlimited FROM users WHERE id = $1 FOR UPDATE", [input.userId]);
      const row = user.rows[0];
      if (row === undefined) return "unknown_user";
      const existing = await client.query("SELECT 1 FROM promo_redemptions WHERE code_hash = $1 AND user_id = $2", [input.codeHash, input.userId]);
      if (existing.rows.length > 0) return row.promo_unlimited === true ? "already" : "withdrawn";
      const count = await client.query<{ count: number }>("SELECT count(*)::int AS count FROM promo_redemptions WHERE code_hash = $1", [input.codeHash]);
      if (Number(count.rows[0]?.count ?? 0) >= input.maxAccounts) return "full";
      await client.query("INSERT INTO promo_redemptions (code_hash, user_id, redeemed_at) VALUES ($1, $2, $3)", [
        input.codeHash,
        input.userId,
        new Date(input.now),
      ]);
      await client.query("UPDATE users SET promo_unlimited = TRUE WHERE id = $1", [input.userId]);
      return "granted";
    });
  }
}
