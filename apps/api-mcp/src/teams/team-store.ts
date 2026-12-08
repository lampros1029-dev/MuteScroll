/** One person in a team, other than its owner. `id` is the handle the owner uses to remove them. */
export interface TeamMember {
  readonly id: string;
  readonly ownerUserId: string;
  readonly memberUserId: string;
  readonly joinedAt: number;
}

/** A pending invite. Only the SHA-256 of the token is stored. Accepting or revoking deletes the row. */
export interface TeamInvite {
  readonly id: string;
  readonly tokenHash: string;
  readonly ownerUserId: string;
  /** Normalized address the invite was sent to. Only an account with this address may accept. */
  readonly email: string;
  readonly createdAt: number;
  readonly expiresAt: number;
}

export interface AcceptInviteInput {
  readonly tokenHash: string;
  /** New membership row id. */
  readonly id: string;
  readonly memberUserId: string;
  /** Members the team may hold besides its owner, as of this request. */
  readonly maxMembers: number;
  readonly now: number;
}

export type AcceptInviteResult = "joined" | "invalid" | "full" | "already_member";

export interface TeamStore {
  /** The team this user is a member of, if any. Owners have no row. */
  membershipOf(memberUserId: string): Promise<TeamMember | undefined>;
  /** A team's members, earliest joined first (ties by id). This order decides who is inside the seat count. */
  listMembers(ownerUserId: string): Promise<TeamMember[]>;
  /** Removes a member of this owner's team. False when the id is not one of theirs. */
  removeMember(ownerUserId: string, id: string): Promise<boolean>;
  /** Ends the user's own membership. False when they are in no team. */
  leave(memberUserId: string): Promise<boolean>;
  /** Stores an invite, replacing a pending one from the same owner to the same address. */
  saveInvite(invite: TeamInvite): Promise<void>;
  /** A team's unexpired invites, oldest first. */
  listInvites(ownerUserId: string, now: number): Promise<TeamInvite[]>;
  /** The unexpired invite for this token hash. Does not consume it. */
  findInvite(tokenHash: string, now: number): Promise<TeamInvite | undefined>;
  /** Revokes an invite of this owner's team. False when the id is not one of theirs. */
  removeInvite(ownerUserId: string, id: string): Promise<boolean>;
  /**
   * One atomic step: checks the invite is live, the user is in no team and the team has room, then
   * adds the member and deletes the invite. Only `joined` consumes the invite.
   */
  acceptInvite(input: AcceptInviteInput): Promise<AcceptInviteResult>;
  /** Removes everything about a deleted account: its team, its invites and its own membership. */
  removeForUser(userId: string): Promise<void>;
  /** Deletes expired invites. Returns how many were removed. */
  pruneExpired(now: number): Promise<number>;
}

export class MemoryTeamStore implements TeamStore {
  private readonly members = new Map<string, TeamMember>();
  private readonly invites = new Map<string, TeamInvite>();

  async membershipOf(memberUserId: string): Promise<TeamMember | undefined> {
    const found = [...this.members.values()].find((member) => member.memberUserId === memberUserId);
    return found === undefined ? undefined : { ...found };
  }

  async listMembers(ownerUserId: string): Promise<TeamMember[]> {
    return [...this.members.values()]
      .filter((member) => member.ownerUserId === ownerUserId)
      .sort((a, b) => a.joinedAt - b.joinedAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
      .map((member) => ({ ...member }));
  }

  async removeMember(ownerUserId: string, id: string): Promise<boolean> {
    const member = this.members.get(id);
    if (member === undefined || member.ownerUserId !== ownerUserId) return false;
    return this.members.delete(id);
  }

  async leave(memberUserId: string): Promise<boolean> {
    const member = await this.membershipOf(memberUserId);
    return member === undefined ? false : this.members.delete(member.id);
  }

  async saveInvite(invite: TeamInvite): Promise<void> {
    for (const existing of [...this.invites.values()]) {
      if (existing.ownerUserId === invite.ownerUserId && existing.email === invite.email) this.invites.delete(existing.id);
    }
    this.invites.set(invite.id, { ...invite });
  }

  async listInvites(ownerUserId: string, now: number): Promise<TeamInvite[]> {
    return [...this.invites.values()]
      .filter((invite) => invite.ownerUserId === ownerUserId && invite.expiresAt > now)
      .sort((a, b) => a.createdAt - b.createdAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
      .map((invite) => ({ ...invite }));
  }

  async findInvite(tokenHash: string, now: number): Promise<TeamInvite | undefined> {
    const found = [...this.invites.values()].find((invite) => invite.tokenHash === tokenHash && invite.expiresAt > now);
    return found === undefined ? undefined : { ...found };
  }

  async removeInvite(ownerUserId: string, id: string): Promise<boolean> {
    const invite = this.invites.get(id);
    if (invite === undefined || invite.ownerUserId !== ownerUserId) return false;
    return this.invites.delete(id);
  }

  async acceptInvite(input: AcceptInviteInput): Promise<AcceptInviteResult> {
    // No await between the checks and the writes: they are one step.
    const invite = [...this.invites.values()].find((entry) => entry.tokenHash === input.tokenHash && entry.expiresAt > input.now);
    if (invite === undefined || invite.ownerUserId === input.memberUserId) return "invalid";
    const all = [...this.members.values()];
    if (all.some((member) => member.memberUserId === input.memberUserId)) return "already_member";
    if (all.filter((member) => member.ownerUserId === invite.ownerUserId).length >= input.maxMembers) return "full";
    this.members.set(input.id, { id: input.id, ownerUserId: invite.ownerUserId, memberUserId: input.memberUserId, joinedAt: input.now });
    this.invites.delete(invite.id);
    return "joined";
  }

  async removeForUser(userId: string): Promise<void> {
    for (const member of [...this.members.values()]) {
      if (member.ownerUserId === userId || member.memberUserId === userId) this.members.delete(member.id);
    }
    for (const invite of [...this.invites.values()]) {
      if (invite.ownerUserId === userId) this.invites.delete(invite.id);
    }
  }

  async pruneExpired(now: number): Promise<number> {
    let removed = 0;
    for (const invite of [...this.invites.values()]) {
      if (invite.expiresAt <= now) {
        this.invites.delete(invite.id);
        removed += 1;
      }
    }
    return removed;
  }
}
