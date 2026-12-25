import type { UserStore } from "../accounts/types.js";
import { authorizeBillingSubject, type BillingLinkStore } from "./billing-links.js";
import type { BillingEventLog } from "./event-log.js";
import type { SubscriptionChange } from "./provider.js";

export type ApplyResult = "applied" | "duplicate" | "ignored";

type GrantChange = Extract<SubscriptionChange, { kind: "grant_pack" | "add_seat" | "remove_seat" }>;
type PlanChange = Exclude<SubscriptionChange, GrantChange>;

/**
 * Applies one verified notification. A repeated event id does not change the plan again.
 * A signature-valid event whose user does not match the checkout link is ignored and does not call setPlan.
 */
export async function applySubscriptionChange(
  users: UserStore,
  events: BillingEventLog,
  links: BillingLinkStore,
  eventId: string,
  change: SubscriptionChange,
  now: number,
): Promise<ApplyResult> {
  if (isGrant(change)) return applyGrant(users, events, links, eventId, change, now);
  const claimed = await events.claim(eventId, now);
  if (!claimed) return "duplicate";
  try {
    const owner = await authorizeBillingSubject(links, change.subject, change.userId);
    if (owner !== change.userId) return "ignored";
    await applyChange(users, events, change, now);
  } catch (error) {
    await events.forget(eventId).catch(() => undefined);
    throw error;
  }
  return "applied";
}

/** Users whose cancel-at-period-end time has arrived become free. */
export async function applyDueDowngrades(users: UserStore, events: BillingEventLog, now: number): Promise<void> {
  const due = await events.dueFree(now);
  for (const userId of due) {
    await users.setPlan(userId, "free");
    await users.setBillingInterval(userId, null);
    await events.clearSchedule(userId);
  }
}

function isGrant(change: SubscriptionChange): change is GrantChange {
  return change.kind === "grant_pack" || change.kind === "add_seat" || change.kind === "remove_seat";
}

/**
 * Packs and seats are recorded by their own Paddle id, so applying one twice changes nothing. The event id is
 * therefore recorded last. If the process dies or the database goes away at any point, either the event is
 * not recorded and Paddle's retry finishes the grant, or everything was already done.
 */
async function applyGrant(
  users: UserStore,
  events: BillingEventLog,
  links: BillingLinkStore,
  eventId: string,
  change: GrantChange,
  now: number,
): Promise<ApplyResult> {
  if (await events.has(eventId)) return "duplicate";
  const authorized = (await authorizeBillingSubject(links, change.subject, change.userId)) === change.userId;
  if (authorized) await writeGrant(users, change, now);
  const first = await events.claim(eventId, now);
  if (!authorized) return "ignored";
  return first ? "applied" : "duplicate";
}

async function writeGrant(users: UserStore, change: GrantChange, now: number): Promise<void> {
  switch (change.kind) {
    case "grant_pack":
      await users.grantPack(change.grantKey, change.userId, change.credits, now);
      return;
    case "add_seat":
      await users.grantSeat(change.grantKey, change.userId, now);
      return;
    case "remove_seat":
      await users.revokeSeat(change.grantKey, change.userId);
      return;
    default: {
      const neverChange: never = change;
      throw neverChange;
    }
  }
}

async function applyChange(users: UserStore, events: BillingEventLog, change: PlanChange, now: number): Promise<void> {
  switch (change.kind) {
    case "assign":
      await users.setPlan(change.userId, change.plan);
      if (change.interval !== null) await users.setBillingInterval(change.userId, change.interval);
      if (change.freeAt !== null && change.freeAt > now) await events.scheduleFree(change.userId, change.freeAt);
      else await events.clearSchedule(change.userId);
      return;
    case "cancel":
      await applyCancel(users, events, change, now);
      return;
    default: {
      const neverChange: never = change;
      throw neverChange;
    }
  }
}

async function applyCancel(
  users: UserStore,
  events: BillingEventLog,
  change: Extract<SubscriptionChange, { kind: "cancel" }>,
  now: number,
): Promise<void> {
  switch (change.when) {
    case "immediate":
      await events.clearSchedule(change.userId);
      await users.setPlan(change.userId, "free");
      await users.setBillingInterval(change.userId, null);
      return;
    case "period_end":
      if (change.effectiveAt !== null && change.effectiveAt > now) {
        await events.scheduleFree(change.userId, change.effectiveAt);
        return;
      }
      await events.clearSchedule(change.userId);
      await users.setPlan(change.userId, "free");
      await users.setBillingInterval(change.userId, null);
      return;
    default: {
      const neverWhen: never = change.when;
      throw neverWhen;
    }
  }
}
