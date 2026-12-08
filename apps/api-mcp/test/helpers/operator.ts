import type { Pool } from "pg";

import { MemoryUserStore } from "../../src/accounts/memory-stores.js";
import type { Stores } from "../../src/stores.js";

/**
 * Sets the operator flag the only way it can be set: directly in the store, as the operator does by
 * hand in the database. The application has no code path for this.
 */
export async function setOperator(stores: Stores, userId: string, isOperator = true): Promise<void> {
  if (stores.users instanceof MemoryUserStore) {
    if (!stores.users.markOperator(userId, isOperator)) throw new Error("account missing");
    return;
  }
  const pool = (stores as Stores & { readonly pool?: Pool }).pool;
  if (pool === undefined) throw new Error("these stores have no way to set the operator flag");
  const result = await pool.query("UPDATE users SET is_operator = $2 WHERE id = $1", [userId, isOperator]);
  if ((result.rowCount ?? 0) === 0) throw new Error("account missing");
}
