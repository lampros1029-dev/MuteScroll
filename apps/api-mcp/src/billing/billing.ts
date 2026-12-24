import { randomUUID } from "node:crypto";

import { payerIdOf, type Caller } from "../caller.js";
import type { CreditQuota } from "../quota/credit-quota.js";
import { creditsLeft, type CreditLedger } from "./credit-ledger.js";
import { nextPeriodStart, periodKey, unlimitedPeriodKey } from "./period.js";
import { planDefinition, type PlanId } from "./plans.js";

/**
 * Credits held when a run starts. The duration is unknown until retrieval, so a run holds the minimum
 * charge; the real cost is committed when the job settles (PRD 20.5).
 */
export const RUN_HOLD_CREDITS = 1;

/**
 * The monthly allowance reported for an account with unlimited credits. Its runs are never refused, so
 * this is only a finite number for the credits bar and for `quota.remaining_this_period`.
 */
export const UNLIMITED_ALLOWANCE_CREDITS = 1_000_000;

/** The ledger refuses a hold only when usage would pass the allowance. Usage can never pass this. */
const NO_LIMIT = Number.MAX_SAFE_INTEGER;

export interface Hold {
  /** Credits this run may use, its own hold included. Null when credits do not limit it. */
  readonly availableCredits: number | null;
  /**
   * Ends the hold: releases it and charges `creditsCharged` (0 for a failed or unused run). Idempotent.
   * Returns what was really charged, which is less when overlapping runs have spent the credits.
   */
  readonly settle: (creditsCharged: number) => Promise<number>;
}

export type HoldOutcome = { readonly ok: true; readonly hold: Hold } | { readonly ok: false; readonly resetAt: number };

export interface BillingDeps {
  readonly quota: CreditQuota;
  readonly ledger: CreditLedger;
  readonly now: () => number;
}

export interface AccountCreditSnapshot {
  readonly remaining: number;
  readonly allowance: number;
  readonly used: number;
  readonly bonus: number;
  readonly resetsAt: number;
}

/** Anonymous runs pay from the sliding-window quota; account runs pay from the plan's monthly credits. */
export class Billing {
  constructor(private readonly deps: BillingDeps) {}

  async hold(caller: Caller, jobId: string): Promise<HoldOutcome> {
    if (caller.kind === "anonymous") return this.holdAnonymous(caller.clientKey);
    // A team member's run is held against the team owner, so the whole team draws on one pool.
    return this.holdAccount(payerIdOf(caller), caller.plan, jobId, caller.unlimited);
  }

  async remaining(caller: Caller): Promise<number> {
    if (caller.kind === "anonymous") return this.deps.quota.remaining(caller.clientKey);
    return (await this.accountSnapshot(payerIdOf(caller), caller.plan, caller.unlimited)).remaining;
  }

  /** Credits a run started now could use. Null when credits do not limit this caller. */
  async available(caller: Caller): Promise<number | null> {
    if (caller.kind === "account" && caller.unlimited) return null;
    return this.remaining(caller);
  }

  /**
   * Monthly allowance, period usage, and pack credits for a signed-in account. An unlimited account
   * reports `UNLIMITED_ALLOWANCE_CREDITS` in place of the plan's allowance; its usage counts
   * free runs too. Once it is not unlimited any more, only its plan usage is reported. Credits a pack paid
   * are never in the usage: they come off `bonus`.
   */
  async accountSnapshot(userId: string, plan: PlanId, unlimited = false): Promise<AccountCreditSnapshot> {
    const now = this.deps.now();
    const balance = await this.deps.ledger.balance(userId, periodKey(now));
    const paid = balance.charged + balance.held;
    const common = { bonus: balance.pack, resetsAt: nextPeriodStart(now) };
    if (unlimited) {
      const allowance = UNLIMITED_ALLOWANCE_CREDITS;
      const used = paid + (await this.deps.ledger.used(userId, unlimitedPeriodKey(now)));
      return { ...common, remaining: Math.max(0, allowance - used) + balance.pack, allowance, used };
    }
    const allowance = planDefinition(plan).monthlyCredits;
    return { ...common, remaining: creditsLeft(allowance, balance), allowance, used: paid };
  }

  resetAt(caller: Caller): number {
    if (caller.kind === "anonymous") return this.deps.quota.resetAt(caller.clientKey);
    return nextPeriodStart(this.deps.now());
  }

  private holdAnonymous(clientKey: string): HoldOutcome {
    if (!this.deps.quota.tryReserve(clientKey)) return { ok: false, resetAt: this.deps.quota.resetAt(clientKey) };
    const hold: Hold = {
      availableCredits: this.deps.quota.remaining(clientKey) + RUN_HOLD_CREDITS,
      settle: async (creditsCharged) => {
        this.deps.quota.settle(clientKey, creditsCharged);
        return creditsCharged;
      },
    };
    return { ok: true, hold };
  }

  private async holdAccount(userId: string, plan: PlanId, jobId: string, unlimited: boolean): Promise<HoldOutcome> {
    const now = this.deps.now();
    const runKey = randomUUID();
    if (unlimited) return this.holdUnlimited(userId, jobId, runKey, now);
    const period = periodKey(now);
    const allowance = planDefinition(plan).monthlyCredits;
    const reserved = await this.deps.ledger.reserve({
      userId,
      jobId,
      runKey,
      period,
      credits: RUN_HOLD_CREDITS,
      allowance,
      now,
    });
    if (!reserved.ok) return { ok: false, resetAt: nextPeriodStart(now) };
    const settle = (creditsCharged: number): Promise<number> =>
      this.deps.ledger.settle({
        userId,
        jobId,
        runKey,
        period,
        reserved: RUN_HOLD_CREDITS,
        charged: creditsCharged,
        allowance,
        now: this.deps.now(),
      });
    try {
      // Read after the reservation, so credits held by runs that are still open are not promised twice.
      const left = creditsLeft(allowance, await this.deps.ledger.balance(userId, period));
      return { ok: true, hold: { availableCredits: left + RUN_HOLD_CREDITS, settle } };
    } catch (error) {
      await settle(0).catch(() => undefined);
      throw error;
    }
  }

  /**
   * An unlimited run is written to the ledger, so its usage stays visible, but under its own period key
   * and against no limit: it is never refused, the charge is not capped, and neither the plan's credits
   * nor pack credits are spent.
   */
  private async holdUnlimited(userId: string, jobId: string, runKey: string, now: number): Promise<HoldOutcome> {
    const period = unlimitedPeriodKey(now);
    await this.deps.ledger.reserve({ userId, jobId, runKey, period, credits: RUN_HOLD_CREDITS, allowance: NO_LIMIT, now });
    const hold: Hold = {
      availableCredits: null,
      settle: (creditsCharged) =>
        this.deps.ledger.settle({
          userId,
          jobId,
          runKey,
          period,
          reserved: RUN_HOLD_CREDITS,
          charged: Math.max(0, creditsCharged),
          now: this.deps.now(),
        }),
    };
    return { ok: true, hold };
  }
}
