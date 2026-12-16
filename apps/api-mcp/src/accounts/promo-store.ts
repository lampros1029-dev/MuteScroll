import type { MemoryUserStore } from "./memory-stores.js";

export interface RedeemUnlimitedInput {
  /** SHA-256 of the normalised code. The code itself never reaches a store. */
  readonly codeHash: string;
  readonly userId: string;
  /** Accounts that may hold this code at once. */
  readonly maxAccounts: number;
  readonly now: number;
}

/**
 * `granted`: the account is unlimited now. `already`: it redeemed this code before and still is.
 * `full`: the cap is reached. `withdrawn`: it redeemed this code before and the operator took it back.
 * `unknown_user`: the account is gone.
 */
export type RedeemUnlimitedResult = "granted" | "already" | "full" | "withdrawn" | "unknown_user";

/** The only writer of `promoUnlimited`. The check against the cap and the grant are one atomic step. */
export interface PromoStore {
  redeemUnlimited(input: RedeemUnlimitedInput): Promise<RedeemUnlimitedResult>;
}

/** Single-process store. `redeemUnlimited` does no I/O, so its check and write are atomic. */
export class MemoryPromoStore implements PromoStore {
  private readonly accountsByCode = new Map<string, Set<string>>();

  constructor(private readonly users: MemoryUserStore) {}

  async redeemUnlimited(input: RedeemUnlimitedInput): Promise<RedeemUnlimitedResult> {
    const unlimited = this.users.promoUnlimited(input.userId);
    if (unlimited === undefined) return "unknown_user";
    const accounts = this.accountsByCode.get(input.codeHash) ?? new Set<string>();
    if (accounts.has(input.userId)) return unlimited ? "already" : "withdrawn";
    // A deleted account frees its place, as the foreign key's cascade does in Postgres.
    for (const id of accounts) {
      if (this.users.promoUnlimited(id) === undefined) accounts.delete(id);
    }
    if (accounts.size >= input.maxAccounts) return "full";
    accounts.add(input.userId);
    this.accountsByCode.set(input.codeHash, accounts);
    this.users.markPromoUnlimited(input.userId, true);
    return "granted";
  }
}
