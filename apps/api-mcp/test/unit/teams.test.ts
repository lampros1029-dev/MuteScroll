import { describe, expect, it } from "vitest";

import type { UserRecord } from "../../src/accounts/types.js";
import { payerIdOf, viewerOf, type Caller } from "../../src/caller.js";
import { canDelete, canView } from "../../src/jobs/ownership.js";
import { dedupeKeyFor } from "../../src/jobs/transcription-service.js";
import { createMemoryStores, type Stores } from "../../src/stores.js";
import { accountCallerFor, activeMemberIds, memberSeats, membershipFor, resolveTeamAccess, teamSeats } from "../../src/teams/access.js";
import { MemoryTeamStore } from "../../src/teams/team-store.js";

const NOW = Date.UTC(2026, 11, 1);
const DAY = 86_400_000;

function stores(): Stores {
  return createMemoryStores({ ttl: { activeMs: 1, succeededMs: 1, accountSucceededMs: 1, failedMs: 1 }, now: () => NOW });
}

let counter = 0;
async function user(all: Stores, plan: UserRecord["plan"] = "free"): Promise<UserRecord> {
  counter += 1;
  return all.users.create({ id: `usr_t${counter}`, email: `t${counter}@example.test`, passwordHash: "scrypt$unused", plan, createdAt: NOW });
}

async function addMember(all: Stores, owner: UserRecord, member: UserRecord, joinedAt: number): Promise<string> {
  const tokenHash = `hash-${member.id}`;
  await all.teams.saveInvite({ id: `tinv_${member.id}`, tokenHash, ownerUserId: owner.id, email: member.email, createdAt: joinedAt, expiresAt: joinedAt + DAY });
  const id = `tm_${member.id}`;
  expect(await all.teams.acceptInvite({ tokenHash, id, memberUserId: member.id, maxMembers: 99, now: joinedAt })).toBe("joined");
  return id;
}

describe("team seats", () => {
  it("counts three people on Team plus bought seats, and none on any other plan", async () => {
    const all = stores();
    const owner = await user(all, "team");
    expect(teamSeats(owner)).toBe(3);
    expect(memberSeats(owner)).toBe(2);
    expect(teamSeats({ ...owner, extraSeats: 2 })).toBe(5);
    expect(memberSeats({ ...owner, extraSeats: 2 })).toBe(4);
    for (const plan of ["free", "creator", "pro"] as const) {
      expect(teamSeats({ ...owner, plan, extraSeats: 4 })).toBe(0);
      expect(memberSeats({ ...owner, plan, extraSeats: 4 })).toBe(0);
    }
  });

  it("puts the earliest joined inside the seat count, with ties broken by id", async () => {
    const all = stores();
    const owner = await user(all, "team");
    const late = await user(all);
    const early = await user(all);
    const tieA = await user(all);
    await addMember(all, owner, late, NOW + 3);
    await addMember(all, owner, early, NOW + 1);
    await addMember(all, owner, tieA, NOW + 3);
    const members = await all.teams.listMembers(owner.id);
    expect(members.map((member) => member.memberUserId)).toEqual([early.id, late.id, tieA.id]);
    expect([...activeMemberIds(owner, members)]).toEqual([`tm_${early.id}`, `tm_${late.id}`]);
    expect((await membershipFor(all, tieA.id))?.active).toBe(false);
    expect((await membershipFor(all, late.id))?.active).toBe(true);
  });
});

describe("resolveTeamAccess", () => {
  it("makes the owner pay for an active member and nobody else", async () => {
    const all = stores();
    const owner = await user(all, "team");
    const member = await user(all, "creator");
    const loner = await user(all, "pro");
    await addMember(all, owner, member, NOW);

    expect(await resolveTeamAccess(all, owner)).toEqual({ billingUserId: owner.id, plan: "team", teamOwnerId: owner.id });
    expect(await resolveTeamAccess(all, member)).toEqual({ billingUserId: owner.id, plan: "team", teamOwnerId: owner.id });
    expect(await resolveTeamAccess(all, loner)).toEqual({ billingUserId: loner.id, plan: "pro", teamOwnerId: null });

    const caller = await accountCallerFor(all, member);
    if (caller.kind !== "account") throw new Error("expected an account");
    expect(caller.userId).toBe(member.id);
    expect(payerIdOf(caller)).toBe(owner.id);
    expect(viewerOf(caller)).toEqual({ userId: member.id, teamOwnerId: owner.id });
  });

  it("falls back to the member's own plan when the owner is not on Team", async () => {
    const all = stores();
    const owner = await user(all, "team");
    const member = await user(all, "creator");
    await addMember(all, owner, member, NOW);
    await all.users.setPlan(owner.id, "free");
    expect(await resolveTeamAccess(all, member)).toEqual({ billingUserId: member.id, plan: "creator", teamOwnerId: null });
  });

  it("treats a person who holds Team as their own team, whatever membership row exists", async () => {
    const all = stores();
    const owner = await user(all, "team");
    const member = await user(all);
    await addMember(all, owner, member, NOW);
    await all.users.setPlan(member.id, "team");
    const upgraded = await all.users.findById(member.id);
    if (upgraded === undefined) throw new Error("missing");
    expect(await resolveTeamAccess(all, upgraded)).toEqual({ billingUserId: member.id, plan: "team", teamOwnerId: member.id });
  });
});

describe("MemoryTeamStore", () => {
  it("never puts one person in two teams, and never lets an owner accept their own invite", async () => {
    const store = new MemoryTeamStore();
    await store.saveInvite({ id: "i1", tokenHash: "h1", ownerUserId: "o1", email: "m@example.test", createdAt: NOW, expiresAt: NOW + DAY });
    await store.saveInvite({ id: "i2", tokenHash: "h2", ownerUserId: "o2", email: "m@example.test", createdAt: NOW, expiresAt: NOW + DAY });
    expect(await store.acceptInvite({ tokenHash: "h1", id: "tm1", memberUserId: "o1", maxMembers: 2, now: NOW })).toBe("invalid");
    expect(await store.acceptInvite({ tokenHash: "h1", id: "tm1", memberUserId: "m", maxMembers: 2, now: NOW })).toBe("joined");
    expect(await store.acceptInvite({ tokenHash: "h1", id: "tm2", memberUserId: "x", maxMembers: 2, now: NOW })).toBe("invalid");
    expect(await store.acceptInvite({ tokenHash: "h2", id: "tm3", memberUserId: "m", maxMembers: 2, now: NOW })).toBe("already_member");
    // The refused accept left the second invite in place.
    expect(await store.findInvite("h2", NOW)).toBeDefined();
    expect(await store.acceptInvite({ tokenHash: "h2", id: "tm4", memberUserId: "n", maxMembers: 0, now: NOW })).toBe("full");
    expect(await store.acceptInvite({ tokenHash: "h2", id: "tm4", memberUserId: "n", maxMembers: 1, now: NOW + DAY })).toBe("invalid");
  });

  it("prunes expired invites and removes only the acting owner's rows", async () => {
    const store = new MemoryTeamStore();
    await store.saveInvite({ id: "i1", tokenHash: "h1", ownerUserId: "o1", email: "a@example.test", createdAt: NOW, expiresAt: NOW + 10 });
    await store.saveInvite({ id: "i2", tokenHash: "h2", ownerUserId: "o1", email: "b@example.test", createdAt: NOW, expiresAt: NOW + DAY });
    expect(await store.removeInvite("o2", "i2")).toBe(false);
    expect(await store.listInvites("o1", NOW + 10)).toHaveLength(1);
    expect(await store.pruneExpired(NOW + 10)).toBe(1);
    await store.acceptInvite({ tokenHash: "h2", id: "tm1", memberUserId: "m", maxMembers: 2, now: NOW });
    expect(await store.removeMember("o2", "tm1")).toBe(false);
    expect(await store.removeMember("o1", "tm1")).toBe(true);
    expect(await store.leave("m")).toBe(false);
  });
});

describe("team job rules", () => {
  const job = { ownerUserId: "creator", teamOwnerId: "boss" };

  it("shows a team job to its creator and to people currently in that team only", () => {
    expect(canView(job, { userId: "creator", teamOwnerId: null })).toBe(true);
    expect(canView(job, { userId: "mate", teamOwnerId: "boss" })).toBe(true);
    expect(canView(job, { userId: "boss", teamOwnerId: "boss" })).toBe(true);
    expect(canView(job, { userId: "mate", teamOwnerId: "other" })).toBe(false);
    expect(canView(job, { userId: "mate", teamOwnerId: null })).toBe(false);
    expect(canView(job, { userId: "mate" })).toBe(false);
    expect(canView(job, { userId: null })).toBe(false);
    // The former owner of a team that no longer exists for them reads only what they created.
    expect(canView(job, { userId: "boss", teamOwnerId: null })).toBe(false);
    expect(canView({ ownerUserId: "a", teamOwnerId: null }, { userId: "b", teamOwnerId: null })).toBe(false);
  });

  it("lets the creator and the team owner delete, not a teammate", () => {
    expect(canDelete(job, { userId: "creator", teamOwnerId: null })).toBe(true);
    expect(canDelete(job, { userId: "boss", teamOwnerId: "boss" })).toBe(true);
    expect(canDelete(job, { userId: "mate", teamOwnerId: "boss" })).toBe(false);
    expect(canDelete(job, { userId: "boss", teamOwnerId: null })).toBe(false);
  });

  it("shares one dedupe scope inside a team and keeps it apart from personal scopes", () => {
    const base = { kind: "account", plan: "team", operator: false, unlimited: false } as const;
    const member: Caller = { ...base, userId: "m", billingUserId: "boss", teamOwnerId: "boss" };
    const owner: Caller = { ...base, userId: "boss", billingUserId: "boss", teamOwnerId: "boss" };
    const alone: Caller = { ...base, plan: "free", userId: "m" };
    const exOwner: Caller = { ...base, plan: "pro", userId: "boss", teamOwnerId: null };
    const url = "https://example.com/video/a";
    expect(dedupeKeyFor(member, url, "en")).toBe(dedupeKeyFor(owner, url, "en"));
    expect(dedupeKeyFor(alone, url, "en")).not.toBe(dedupeKeyFor(member, url, "en"));
    expect(dedupeKeyFor(exOwner, url, "en")).not.toBe(dedupeKeyFor(owner, url, "en"));
    expect(dedupeKeyFor(alone, url, "en")).toBe("user:m|https://example.com/video/a|en");
  });
});
