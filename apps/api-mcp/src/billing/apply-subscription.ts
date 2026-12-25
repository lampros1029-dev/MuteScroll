import type { UserStore } from "../accounts/types.js";
import type { Purchase } from "../attribution/types.js";
import { authorizeBillingSubject, type BillingLinkStore } from "./billing-links.js";
import type { BillingEventLog, PlanUpdate, PlanUpdateResult } from "./event-log.js";
import type { SubscriptionChange } from "./provider.js";

/** `outdated`: the event is older than one that already set the plan, so it changes nothing. */
export type ApplyResult = PlanUpdateResult | "ignored";

export interface EventDetails {
  /** When the event happened at Paddle. */
  readonly occurredAt?: number | null;
  /** The statistics row for the payment this event reports. */
  readonly purchase?: Purchase | null;
}

type GrantChange = Extract<SubscriptionChange, { kind: "grant_pack" | "add_seat" | "remove_seat" }>;
type PlanChange = Exclude<SubscriptionChange, GrantChange>;

/**
 * Applies one verified notification. A repeated event id changes nothing.
 * A signature-valid event whose user does not match the checkout link is ignored and changes nothing.
 *
 * The event id is never recorded before the change is safe, so if the process dies or the database goes away
 * at any point, Paddle's retry finishes the work:
 * - A plan change has no id of its own. It is written in one transaction with the event id, so an event that took
 *   effect cannot run again. One that arrives after a newer event is recorded and changes nothing: each event
 *   carries the whole state of the subscription, so the newest one is right on its own.
 * - Packs and seats are recorded by their own Paddle id, so applying one twice changes nothing, and a cancelled
 *   seat cannot come back. The event id is recorded last, together with `purchase`.
 */
export async function applySubscriptionChange(
  users: UserStore,
  events: BillingEventLog,
  links: BillingLinkStore,
  eventId: string,
  change: SubscriptionChange,
  now: number,
  { occurredAt = null, purchase = null }: EventDetails = {},
): Promise<ApplyResult> {
  if (await events.has(eventId)) return "duplicate";
  const owner = await authorizeBillingSubject(links, change.subject, change.userId);
  if (owner !== change.userId) {
    await events.claim(eventId, now);
    return "ignored";
  }
  if (!isGrant(change)) return events.applyPlan(eventId, change.userId, { ...planChange(change, now), occurredAt }, now);
  await writeGrant(users, change, now);
  return (await events.claim(eventId, now, purchase)) ? "applied" : "duplicate";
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

async function writeGrant(users: UserStore, change: GrantChange, now: number): Promise<void> {
  switch (change.kind) {
    case "grant_pack":
      await users.grantPack(change.grantKey, change.userId, change.credits, now);
      return;
    case "add_seat":
      await users.grantSeat(change.grantKey, change.userId, now);
      return;
    case "remove_seat":
      await users.revokeSeat(change.grantKey, change.userId, now);
      return;
    default: {
      const neverChange: never = change;
      throw neverChange;
    }
  }
}

function planChange(change: PlanChange, now: number): Omit<PlanUpdate, "occurredAt"> {
  switch (change.kind) {
    case "assign":
      return {
        plan: change.plan,
        ...(change.interval === null ? {} : { interval: change.interval }),
        freeAt: change.freeAt !== null && change.freeAt > now ? change.freeAt : null,
      };
    case "cancel":
      // At period end the plan stays as it is until then.
      if (change.when === "period_end" && change.effectiveAt !== null && change.effectiveAt > now) return { freeAt: change.effectiveAt };
      return { plan: "free", interval: null, freeAt: null };
    default: {
      const neverChange: never = change;
      throw neverChange;
    }
  }
}
