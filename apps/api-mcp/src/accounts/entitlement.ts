import type { PlanId } from "../billing/plans.js";
import type { UserRecord } from "./types.js";

/**
 * Accounts whose runs are never refused for credits: the operator's own, and accounts that redeemed the
 * unlimited promo code. It grants nothing else. API keys and Team seats are decided on their own.
 */
export function hasUnlimitedCredits(user: UserRecord): boolean {
  return user.isOperator || user.promoUnlimited;
}

/**
 * The plan whose limits (longest file, exports) apply to a person on their own. The unlimited promo code
 * gives at least Pro's. `users.plan` itself is not changed, and a Team plan keeps its Team limits.
 */
export function effectivePlan(user: UserRecord): PlanId {
  if (!user.promoUnlimited) return user.plan;
  switch (user.plan) {
    case "free":
    case "creator":
      return "pro";
    case "pro":
    case "team":
      return user.plan;
    default: {
      const neverPlan: never = user.plan;
      return neverPlan;
    }
  }
}
