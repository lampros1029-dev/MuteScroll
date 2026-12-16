import type { PlanId } from "./billing/plans.js";

/**
 * Who is making a request. Anonymous callers pay from the IP quota (PRD D5); accounts pay from
 * their plan's monthly credits and own the jobs they create.
 *
 * `unlimited` means runs are never refused for credits: the operator's account, or one that redeemed the
 * unlimited promo code. `operator` is the account's `isOperator` flag and adds only the server's longest
 * file. `plan` already carries the limits a promo code gives (see `effectivePlan`).
 *
 * `userId` is always the real person. For an active member of a team, `plan` is `team`,
 * `billingUserId` is the team owner (whose credits pay) and `teamOwnerId` names the team whose shared
 * library the person uses. Both are worked out by the server from the session; no request sets them.
 * Left out, the person pays for themselves and is in no team.
 */
export type Caller =
  | { readonly kind: "anonymous"; readonly clientKey: string }
  | {
      readonly kind: "account";
      readonly userId: string;
      readonly plan: PlanId;
      readonly operator: boolean;
      readonly unlimited: boolean;
      readonly billingUserId?: string;
      readonly teamOwnerId?: string | null;
    };

/** Who may read a job. `userId: null` is an anonymous viewer. `teamOwnerId` is the viewer's team, if any. */
export interface Viewer {
  readonly userId: string | null;
  readonly teamOwnerId?: string | null;
}

export function viewerOf(caller: Caller): Viewer {
  return caller.kind === "account" ? { userId: caller.userId, teamOwnerId: caller.teamOwnerId ?? null } : { userId: null };
}

/** The account whose credits pay for this caller's runs. */
export function payerIdOf(caller: Extract<Caller, { kind: "account" }>): string {
  return caller.billingUserId ?? caller.userId;
}

/** Key for per-caller rate limits. Accounts share one bucket across MCP and REST. */
export function rateKeyFor(caller: Caller): string {
  return caller.kind === "account" ? `user:${caller.userId}` : caller.clientKey;
}
