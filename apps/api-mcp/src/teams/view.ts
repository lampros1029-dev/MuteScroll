import type { UserRecord } from "../accounts/types.js";
import { activeMemberIds, membershipFor, teamSeats, type TeamStores } from "./access.js";
import type { TeamInvite } from "./team-store.js";

function iso(epochMs: number): string {
  return new Date(epochMs).toISOString();
}

export function inviteView(invite: TeamInvite) {
  return { id: invite.id, email: invite.email, expires_at: iso(invite.expiresAt) };
}

/**
 * The `team` block of GET /v1/me and GET /v1/team. Null for an account that neither holds Team nor is
 * a member. It names other people by email and date only: no user ids, plans or flags. `id` on a
 * member or invite is the row's own handle, used to remove or revoke it.
 */
export async function teamView(stores: TeamStores, user: UserRecord, now: number) {
  // An owner who left Team keeps the view while people or invites remain, so they can still remove them.
  const holdsTeam = user.plan === "team" || (await stores.teams.listMembers(user.id)).length > 0 || (await stores.teams.listInvites(user.id, now)).length > 0;
  const owned = holdsTeam ? await ownedView(stores, user, now) : null;
  const membership = await membershipFor(stores, user.id);
  if (owned === null && membership === undefined) return null;
  return {
    role: owned !== null ? ("owner" as const) : ("member" as const),
    owned,
    member_of:
      membership === undefined
        ? null
        : {
            owner_email: membership.owner.email,
            joined_at: iso(membership.member.joinedAt),
            // A person with their own Team plan uses that plan, so a membership elsewhere is not in effect.
            active: user.plan !== "team" && membership.active,
          },
  };
}

async function ownedView(stores: TeamStores, owner: UserRecord, now: number) {
  const members = await stores.teams.listMembers(owner.id);
  const active = activeMemberIds(owner, members);
  const rows = [];
  for (const member of members) {
    const person = await stores.users.findById(member.memberUserId);
    if (person === undefined) continue;
    rows.push({
      id: member.id,
      email: person.email,
      joined_at: iso(member.joinedAt),
      status: active.has(member.id) ? ("active" as const) : ("over_limit" as const),
    });
  }
  const invites = await stores.teams.listInvites(owner.id, now);
  return {
    // The owner takes one seat. `used` can pass `total` after a seat is cancelled: the extra members are `over_limit`.
    // `total` is 0 once the owner is no longer on Team: every member is then `over_limit`.
    seats: { total: teamSeats(owner), used: 1 + rows.length },
    members: rows,
    invites: invites.map(inviteView),
  };
}

export type TeamView = Awaited<ReturnType<typeof teamView>>;
