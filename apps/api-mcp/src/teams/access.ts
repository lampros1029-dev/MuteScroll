import { effectivePlan, hasUnlimitedCredits } from "../accounts/entitlement.js";
import type { UserRecord, UserStore } from "../accounts/types.js";
import { includedSeats, type PlanId } from "../billing/plans.js";
import type { Caller } from "../caller.js";
import type { TeamMember, TeamStore } from "./team-store.js";

export interface TeamStores {
  readonly users: UserStore;
  readonly teams: TeamStore;
}

/** What a signed-in person may draw on right now. Worked out from the stores on every request. */
export interface TeamAccess {
  /** Whose monthly allowance and pack credits pay: the team owner for an active member, otherwise the person. */
  readonly billingUserId: string;
  /** The plan whose limits apply: `team` for an active member, otherwise the person's own (see `effectivePlan`). */
  readonly plan: PlanId;
  /** The team whose shared library this person reads and writes. Null outside a team. */
  readonly teamOwnerId: string | null;
}

export interface Membership {
  readonly member: TeamMember;
  readonly owner: UserRecord;
  /** True while the owner is on Team and this member is inside the seat count. */
  readonly active: boolean;
}

/** People a team holds in total: the seats included with Team plus the extra seats the owner bought. */
export function teamSeats(owner: UserRecord): number {
  return owner.plan === "team" ? includedSeats("team") + owner.extraSeats : 0;
}

/** Members a team may hold besides its owner, who takes one seat. Zero when the owner is not on Team. */
export function memberSeats(owner: UserRecord): number {
  return Math.max(0, teamSeats(owner) - 1);
}

/** Ids of the members inside the seat count: earliest joined first. `members` is in store order. */
export function activeMemberIds(owner: UserRecord, members: readonly TeamMember[]): Set<string> {
  return new Set(members.slice(0, memberSeats(owner)).map((member) => member.id));
}

/** The user's membership row, its team owner, and whether it is in effect. Undefined when they are in no team. */
export async function membershipFor(stores: TeamStores, userId: string): Promise<Membership | undefined> {
  const member = await stores.teams.membershipOf(userId);
  if (member === undefined) return undefined;
  const owner = await stores.users.findById(member.ownerUserId);
  if (owner === undefined) return undefined;
  if (memberSeats(owner) === 0) return { member, owner, active: false };
  const active = activeMemberIds(owner, await stores.teams.listMembers(owner.id)).has(member.id);
  return { member, owner, active };
}

/**
 * A Team owner uses their own plan and shares their library. A member whose membership is in effect is
 * paid for by the owner and gets the Team limits. Everyone else, including a member of a team whose
 * owner left Team or who is outside the seat count, is on their own plan and credits. A person who
 * holds a Team plan is always treated as that team's owner, never as someone else's member.
 */
export async function resolveTeamAccess(stores: TeamStores, user: UserRecord): Promise<TeamAccess> {
  if (user.plan === "team") return { billingUserId: user.id, plan: "team", teamOwnerId: user.id };
  const membership = await membershipFor(stores, user.id);
  if (membership === undefined || !membership.active) return { billingUserId: user.id, plan: effectivePlan(user), teamOwnerId: null };
  // Unlimited use is the person's own: it is never charged to anyone else.
  return { billingUserId: hasUnlimitedCredits(user) ? user.id : membership.owner.id, plan: "team", teamOwnerId: membership.owner.id };
}

export function accountCaller(user: UserRecord, access: TeamAccess): Caller {
  return {
    kind: "account",
    userId: user.id,
    plan: access.plan,
    operator: user.isOperator,
    unlimited: hasUnlimitedCredits(user),
    billingUserId: access.billingUserId,
    teamOwnerId: access.teamOwnerId,
  };
}

export async function accountCallerFor(stores: TeamStores, user: UserRecord): Promise<Caller> {
  return accountCaller(user, await resolveTeamAccess(stores, user));
}
