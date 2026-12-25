/**
 * Append-only credit ledger for accounts (PRD 20.5). Each job run writes at most four rows, keyed by
 * `reserve:<runKey>`, `release:<runKey>`, `charge:<runKey>` and `pack:<runKey>`, so retries never double-count.
 * Usage in a period = reserves + charges - releases.
 *
 * A run spends the plan's credits first and pack credits after them. What the pack paid is recorded under
 * `PACK_PERIOD` and taken off the pack balance in the same step, so it never counts as plan usage too.
 */

/** Where charges paid by pack credits are recorded. Not a real month, so no month's plan usage includes them. */
export const PACK_PERIOD = "0000-00";

export interface ReserveInput {
  readonly userId: string;
  readonly jobId: string;
  /** One key per job run (a continued upload is a new run). */
  readonly runKey: string;
  readonly period: string;
  readonly credits: number;
  /** The plan's credits for the period. Pack credits are added by the ledger. */
  readonly allowance: number;
  readonly now: number;
}

export interface SettleInput {
  readonly userId: string;
  readonly jobId: string;
  readonly runKey: string;
  readonly period: string;
  /** Credits the reservation held; released in full. */
  readonly reserved: number;
  /** Credits the finished job cost (0 when the job failed). */
  readonly charged: number;
  /**
   * The plan's credits for the period. The cost is then paid by the plan, next by the pack, and no further.
   * Left out, the whole cost is recorded in the period and the pack is not touched.
   */
  readonly allowance?: number;
  readonly now: number;
}

export interface CreditBalance {
  /** Credits charged to the plan in the period. */
  readonly charged: number;
  /** Credits held by runs that are still open. */
  readonly held: number;
  /** Pack credits left on the account. */
  readonly pack: number;
}

export interface CreditLedger {
  /** Holds credits while the period and the pack have room. `ok: false` writes nothing. Idempotent per run. */
  reserve(input: ReserveInput): Promise<{ readonly ok: boolean }>;
  /**
   * Releases the hold, records the charge and takes the pack's part off the pack, in one step. Once a charge
   * is recorded, settling the run again changes nothing. Returns the credits the run was charged.
   */
  settle(input: SettleInput): Promise<number>;
  /**
   * Releases holds created at or before `cutoff` that were never settled, e.g. after a crash.
   * It writes the same `release:<runKey>` row that settle would, so a late settle still charges
   * correctly and never releases twice. Returns how many holds were released.
   */
  releaseStaleHolds(cutoff: number, now: number): Promise<number>;
  /** Credits in use for a user in a period (charges plus holds that are still open). */
  used(userId: string, period: string): Promise<number>;
  /** The same usage in its parts, with the pack balance, read together. */
  balance(userId: string, period: string): Promise<CreditBalance>;
}

/** Credits a new run could use. Usage above the plan (after a move to a smaller one) is not owed by the pack. */
export function creditsLeft(allowance: number, balance: CreditBalance): number {
  return Math.max(0, Math.max(0, allowance - balance.charged) + balance.pack - balance.held);
}

/** Who pays for a finished run: the plan first, then the pack, never credits that other open runs hold. */
export function splitCharge(cost: number, allowance: number, balance: CreditBalance): { readonly plan: number; readonly pack: number } {
  const total = Math.max(0, Math.min(cost, creditsLeft(allowance, balance)));
  const plan = Math.min(total, Math.max(0, allowance - balance.charged));
  return { plan, pack: total - plan };
}

export function reserveKey(runKey: string): string {
  return `reserve:${runKey}`;
}

export function releaseKey(runKey: string): string {
  return `release:${runKey}`;
}

export function chargeKey(runKey: string): string {
  return `charge:${runKey}`;
}

export function packKey(runKey: string): string {
  return `pack:${runKey}`;
}
