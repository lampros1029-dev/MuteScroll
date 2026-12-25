import type { MemoryUserStore } from "../accounts/memory-stores.js";
import { MemoryConversionEventStore } from "../attribution/memory-attribution.js";
import type { Purchase } from "../attribution/types.js";
import type { PlanId } from "./plans.js";
import type { BillingInterval } from "./provider.js";

/** What one Paddle event does to an account's plan. A field that is left out stays as it is. */
export interface PlanUpdate {
  readonly plan?: PlanId;
  readonly interval?: BillingInterval | null;
  /** When the account becomes free. Null means it does not, and drops a time that was set before. */
  readonly freeAt: number | null;
}

/** Processed Paddle notification ids, plus cancels that take effect at period end. */
export interface BillingEventLog {
  /** True when this event id is already recorded. */
  has(eventId: string): Promise<boolean>;
  /**
   * Records the event id, and the purchase it reports if there is one, in one step.
   * False, with nothing written, when the event id is already recorded.
   */
  claim(eventId: string, now: number, purchase?: Purchase | null): Promise<boolean>;
  /**
   * Records the event id and changes the user's plan, interval and scheduled downgrade, all or nothing.
   * False, with nothing written, when the event id is already recorded.
   */
  applyPlan(eventId: string, userId: string, update: PlanUpdate, now: number): Promise<boolean>;
  clearSchedule(userId: string): Promise<void>;
  dueFree(now: number): Promise<readonly string[]>;
}

/** Process-local log used when DATABASE_URL is unset. Lost on restart. */
export class MemoryBillingEventLog implements BillingEventLog {
  private readonly seen = new Set<string>();
  private readonly downgrades = new Map<string, number>();

  constructor(
    private readonly users: MemoryUserStore,
    private readonly conversions: MemoryConversionEventStore = new MemoryConversionEventStore(),
  ) {}

  async has(eventId: string): Promise<boolean> {
    return this.seen.has(eventId);
  }

  // Neither method does I/O between its writes, so each one is a single step.
  async claim(eventId: string, now: number, purchase: Purchase | null = null): Promise<boolean> {
    if (this.seen.has(eventId)) return false;
    this.seen.add(eventId);
    if (purchase !== null) this.conversions.addPurchase(purchase, now);
    return true;
  }

  async applyPlan(eventId: string, userId: string, update: PlanUpdate, _now: number): Promise<boolean> {
    if (this.seen.has(eventId)) return false;
    this.seen.add(eventId);
    this.users.updatePlan(userId, update);
    if (update.freeAt === null) this.downgrades.delete(userId);
    else this.downgrades.set(userId, update.freeAt);
    return true;
  }

  async clearSchedule(userId: string): Promise<void> {
    this.downgrades.delete(userId);
  }

  async dueFree(now: number): Promise<readonly string[]> {
    return [...this.downgrades.entries()].filter(([, at]) => at <= now).map(([userId]) => userId);
  }
}
