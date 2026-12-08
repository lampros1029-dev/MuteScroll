import type { Pool } from "pg";

import type { AcceptInviteInput, AcceptInviteResult, TeamInvite, TeamMember, TeamStore } from "../teams/team-store.js";
import { withTransaction } from "./pool.js";

interface MemberRow {
  readonly id: string;
  readonly owner_user_id: string;
  readonly member_user_id: string;
  readonly joined_at: Date;
}

interface InviteRow {
  readonly id: string;
  readonly token_hash: string;
  readonly owner_user_id: string;
  readonly email: string;
  readonly created_at: Date;
  readonly expires_at: Date;
}

export class PgTeamStore implements TeamStore {
  constructor(private readonly pool: Pool) {}

  async membershipOf(memberUserId: string): Promise<TeamMember | undefined> {
    const result = await this.pool.query<MemberRow>("SELECT * FROM team_members WHERE member_user_id = $1", [memberUserId]);
    const row = result.rows[0];
    return row === undefined ? undefined : toMember(row);
  }

  async listMembers(ownerUserId: string): Promise<TeamMember[]> {
    const result = await this.pool.query<MemberRow>("SELECT * FROM team_members WHERE owner_user_id = $1 ORDER BY joined_at, id", [ownerUserId]);
    return result.rows.map(toMember);
  }

  async removeMember(ownerUserId: string, id: string): Promise<boolean> {
    const result = await this.pool.query("DELETE FROM team_members WHERE owner_user_id = $1 AND id = $2", [ownerUserId, id]);
    return (result.rowCount ?? 0) > 0;
  }

  async leave(memberUserId: string): Promise<boolean> {
    const result = await this.pool.query("DELETE FROM team_members WHERE member_user_id = $1", [memberUserId]);
    return (result.rowCount ?? 0) > 0;
  }

  async saveInvite(invite: TeamInvite): Promise<void> {
    await withTransaction(this.pool, async (client) => {
      await client.query("DELETE FROM team_invites WHERE owner_user_id = $1 AND email = $2", [invite.ownerUserId, invite.email]);
      await client.query(
        "INSERT INTO team_invites (id, token_hash, owner_user_id, email, created_at, expires_at) VALUES ($1, $2, $3, $4, $5, $6)",
        [invite.id, invite.tokenHash, invite.ownerUserId, invite.email, new Date(invite.createdAt), new Date(invite.expiresAt)],
      );
    });
  }

  async listInvites(ownerUserId: string, now: number): Promise<TeamInvite[]> {
    const result = await this.pool.query<InviteRow>(
      "SELECT * FROM team_invites WHERE owner_user_id = $1 AND expires_at > $2 ORDER BY created_at, id",
      [ownerUserId, new Date(now)],
    );
    return result.rows.map(toInvite);
  }

  async findInvite(tokenHash: string, now: number): Promise<TeamInvite | undefined> {
    const result = await this.pool.query<InviteRow>("SELECT * FROM team_invites WHERE token_hash = $1 AND expires_at > $2", [
      tokenHash,
      new Date(now),
    ]);
    const row = result.rows[0];
    return row === undefined ? undefined : toInvite(row);
  }

  async removeInvite(ownerUserId: string, id: string): Promise<boolean> {
    const result = await this.pool.query("DELETE FROM team_invites WHERE owner_user_id = $1 AND id = $2", [ownerUserId, id]);
    return (result.rowCount ?? 0) > 0;
  }

  async acceptInvite(input: AcceptInviteInput): Promise<AcceptInviteResult> {
    return withTransaction(this.pool, async (client) => {
      const invited = await client.query<InviteRow>("SELECT * FROM team_invites WHERE token_hash = $1 AND expires_at > $2 FOR UPDATE", [
        input.tokenHash,
        new Date(input.now),
      ]);
      const invite = invited.rows[0];
      if (invite === undefined || invite.owner_user_id === input.memberUserId) return "invalid";
      // Accepts for one team run one at a time, so two people cannot take the last seat together.
      const owner = await client.query("SELECT id FROM users WHERE id = $1 FOR UPDATE", [invite.owner_user_id]);
      if (owner.rows.length === 0) return "invalid";
      const existing = await client.query("SELECT 1 FROM team_members WHERE member_user_id = $1", [input.memberUserId]);
      if (existing.rows.length > 0) return "already_member";
      const count = await client.query<{ count: number }>("SELECT count(*)::int AS count FROM team_members WHERE owner_user_id = $1", [
        invite.owner_user_id,
      ]);
      if (Number(count.rows[0]?.count ?? 0) >= input.maxMembers) return "full";
      const inserted = await client.query(
        `INSERT INTO team_members (id, owner_user_id, member_user_id, joined_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (member_user_id) DO NOTHING`,
        [input.id, invite.owner_user_id, input.memberUserId, new Date(input.now)],
      );
      if ((inserted.rowCount ?? 0) === 0) return "already_member";
      await client.query("DELETE FROM team_invites WHERE id = $1", [invite.id]);
      return "joined";
    });
  }

  async removeForUser(userId: string): Promise<void> {
    await this.pool.query("DELETE FROM team_members WHERE owner_user_id = $1 OR member_user_id = $1", [userId]);
    await this.pool.query("DELETE FROM team_invites WHERE owner_user_id = $1", [userId]);
  }

  async pruneExpired(now: number): Promise<number> {
    const result = await this.pool.query("DELETE FROM team_invites WHERE expires_at <= $1", [new Date(now)]);
    return result.rowCount ?? 0;
  }
}

function toMember(row: MemberRow): TeamMember {
  return { id: row.id, ownerUserId: row.owner_user_id, memberUserId: row.member_user_id, joinedAt: row.joined_at.getTime() };
}

function toInvite(row: InviteRow): TeamInvite {
  return {
    id: row.id,
    tokenHash: row.token_hash,
    ownerUserId: row.owner_user_id,
    email: row.email,
    createdAt: row.created_at.getTime(),
    expiresAt: row.expires_at.getTime(),
  };
}
