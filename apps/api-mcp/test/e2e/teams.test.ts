import { describe, expect, it } from "vitest";

import { periodKey, unlimitedPeriodKey } from "../../src/billing/period.js";
import { planDefinition } from "../../src/billing/plans.js";
import { MailDeliveryError, type OutboundMail } from "../../src/mail/gmail.js";
import { FakeWorker, delay } from "../helpers/fake-worker.js";
import { sampleUrl, transcriptFixture } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { setOperator } from "../helpers/operator.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, sessionHeaders, signUp, type AccountSession, type ApiResult } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

interface Outbox {
  readonly mailer: { configured: true; send(mail: OutboundMail): Promise<void> };
  readonly sent: OutboundMail[];
}

function outbox(): Outbox {
  const sent: OutboundMail[] = [];
  return { sent, mailer: { configured: true, async send(mail) { sent.push(mail); } } };
}

function tokenFrom(text: string): string {
  const match = /token=([A-Za-z0-9_-]+)/.exec(text);
  if (match?.[1] === undefined) throw new Error("mail did not include a token");
  return match[1];
}

async function userOf(server: RunningServer, session: AccountSession) {
  const user = await server.ctx.stores.users.findByEmail(session.email);
  if (user === undefined) throw new Error("account missing");
  return user;
}

/** A signed-up account on the Team plan. */
async function teamOwner(server: RunningServer): Promise<AccountSession> {
  const session = await signUp(server);
  await server.ctx.stores.users.setPlan((await userOf(server, session)).id, "team");
  return session;
}

/** A signed-up account whose address is confirmed, as the invite flow requires. */
async function verifiedAccount(server: RunningServer): Promise<AccountSession> {
  const session = await signUp(server);
  await server.ctx.stores.users.markEmailVerified((await userOf(server, session)).id, Date.now());
  return session;
}

function invite(server: RunningServer, owner: AccountSession, email: string): Promise<ApiResult> {
  return api(server, "/v1/team/invites", { method: "POST", headers: sessionHeaders(owner), json: { email } });
}

function accept(server: RunningServer, session: AccountSession, token: string): Promise<ApiResult> {
  return api(server, "/v1/team/accept", { method: "POST", headers: sessionHeaders(session), json: { token } });
}

/** Invites the account and accepts as it. Returns the invite token that was used. */
async function join(server: RunningServer, mail: Outbox, owner: AccountSession, member: AccountSession): Promise<string> {
  const invited = await invite(server, owner, member.email);
  if (invited.status !== 201) throw new Error(`invite failed with ${invited.status}: ${invited.text}`);
  const token = tokenFrom(mail.sent.at(-1)?.text ?? "");
  const accepted = await accept(server, member, token);
  if (accepted.status !== 200) throw new Error(`accept failed with ${accepted.status}: ${accepted.text}`);
  return token;
}

async function me(server: RunningServer, session: AccountSession): Promise<ApiResult> {
  return api(server, "/v1/me", { headers: { cookie: session.cookie } });
}

function transcribe(server: RunningServer, session: AccountSession, id: string, extra: Record<string, unknown> = {}): Promise<ApiResult> {
  return api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(session), json: { url: sampleUrl(id), ...extra } });
}

async function usedBy(server: RunningServer, session: AccountSession): Promise<number> {
  const { ledger } = server.ctx.stores;
  const { id } = await userOf(server, session);
  const now = server.ctx.now();
  return (await ledger.used(id, periodKey(now))) + (await ledger.used(id, unlimitedPeriodKey(now)));
}

async function eventually(check: () => Promise<boolean> | boolean, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(10, undefined);
  }
}

async function libraryIds(server: RunningServer, session: AccountSession): Promise<string[]> {
  const result = await api(server, "/v1/library", { headers: { cookie: session.cookie } });
  expect(result.status).toBe(200);
  return (result.body.items as Array<{ id: string }>).map((item) => item.id);
}

const TEAM = planDefinition("team");
const FREE = planDefinition("free");

describe.each(STORE_MODES)("teams on $name stores", (mode) => {
  const start = serverStarter(mode);

  async function teamOfTwo() {
    const mail = outbox();
    const worker = new FakeWorker();
    const server = await start({}, worker, { mailer: mail.mailer });
    const owner = await teamOwner(server);
    const member = await verifiedAccount(server);
    await join(server, mail, owner, member);
    return { server, mail, worker, owner, member };
  }

  describe("joining", () => {
    it("invites by email, joins with the mailed link, and shows each side only what it needs", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const member = await verifiedAccount(server);

      const alone = await me(server, owner);
      expect(alone.body.team).toEqual({ role: "owner", owned: { seats: { total: 3, used: 1 }, members: [], invites: [] }, member_of: null });
      expect((await me(server, member)).body.team).toBeNull();

      const invited = await invite(server, owner, member.email.toUpperCase());
      expect(invited.status).toBe(201);
      expect(invited.body.invite).toEqual({ id: expect.stringMatching(/^tinv_/), email: member.email, expires_at: expect.any(String) });
      const expiresIn = Date.parse(invited.body.invite.expires_at) - Date.now();
      expect(expiresIn).toBeGreaterThan(6.9 * 86_400_000);
      expect(expiresIn).toBeLessThanOrEqual(7 * 86_400_000);
      expect(mail.sent).toHaveLength(1);
      expect(mail.sent[0]?.to).toBe(member.email);
      expect(mail.sent[0]?.text).toContain("/team/join?token=");
      const token = tokenFrom(mail.sent[0]?.text ?? "");
      // Only the hash is stored, and the response never carries the token.
      expect(invited.text).not.toContain(token);
      const stored = await server.ctx.stores.teams.listInvites((await userOf(server, owner)).id, Date.now());
      expect(stored[0]?.tokenHash).not.toBe(token);
      expect(stored[0]?.tokenHash).toMatch(/^[0-9a-f]{64}$/);

      const pending = await api(server, "/v1/team", { headers: { cookie: owner.cookie } });
      expect(pending.body.team.owned.invites).toEqual([invited.body.invite]);
      expect(pending.body.team.owned.seats).toEqual({ total: 3, used: 1 });

      const accepted = await accept(server, member, token);
      expect(accepted.status).toBe(200);
      expect(accepted.body.team).toEqual({
        role: "member",
        owned: null,
        member_of: { owner_email: owner.email, joined_at: expect.any(String), active: true },
      });

      const ownerMe = await me(server, owner);
      expect(ownerMe.body.team.owned).toEqual({
        seats: { total: 3, used: 2 },
        members: [{ id: expect.stringMatching(/^tm_/), email: member.email, joined_at: expect.any(String), status: "active" }],
        invites: [],
      });
      const memberMe = await me(server, member);
      // The member keeps their own plan; the credits shown are the team's pool.
      expect(memberMe.body.plan).toBe("free");
      expect(memberMe.body.credits).toMatchObject({ allowance: TEAM.monthlyCredits, remaining: TEAM.monthlyCredits, used: 0 });
      expect(memberMe.body.team.member_of.owner_email).toBe(owner.email);

      // Nothing but emails and dates about the other person: no user ids, no operator flag.
      const ownerId = (await userOf(server, owner)).id;
      const memberId = (await userOf(server, member)).id;
      for (const text of [ownerMe.text, memberMe.text, accepted.text, pending.text]) {
        expect(text).not.toContain(ownerId);
        expect(text).not.toContain(memberId);
        expect(text).not.toMatch(/operator/i);
      }

      // Single use.
      const again = await accept(server, member, token);
      expect(again.status).toBe(400);
    });

    it("requires a signed-in website session with the CSRF header on every write", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const writes: Array<[string, string, unknown]> = [
        ["POST", "/v1/team/invites", { email: "someone@example.test" }],
        ["DELETE", "/v1/team/invites/tinv_x", undefined],
        ["DELETE", "/v1/team/members/tm_x", undefined],
        ["POST", "/v1/team/accept", { token: "x" }],
        ["POST", "/v1/team/leave", undefined],
      ];
      for (const [method, path, json] of writes) {
        const anonymous = await api(server, path, { method, json });
        expect(anonymous.status, `${method} ${path} anonymous`).toBe(401);
        const noCsrf = await api(server, path, { method, json, headers: { cookie: owner.cookie } });
        expect(noCsrf.status, `${method} ${path} without csrf`).toBe(403);
        expect(noCsrf.body.error.code).toBe("csrf_failed");
      }
      expect((await api(server, "/v1/team")).status).toBe(401);
      expect(mail.sent).toHaveLength(0);

      // An API key is not a website session: teams are not managed with it.
      const key = await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(owner) });
      const bearer = { authorization: `Bearer ${key.body.key}` };
      expect((await api(server, "/v1/team", { headers: bearer })).status).toBe(403);
      expect((await api(server, "/v1/team/invites", { method: "POST", headers: bearer, json: { email: "a@example.test" } })).status).toBe(403);
      expect(mail.sent).toHaveLength(0);
    });

    it("only lets a Team owner invite, and refuses their own address and bad input", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const free = await verifiedAccount(server);
      const refused = await invite(server, free, "friend@example.test");
      expect(refused.status).toBe(403);
      expect(refused.body.error.code).toBe("plan_required");

      const owner = await teamOwner(server);
      expect((await invite(server, owner, owner.email)).status).toBe(400);
      expect((await invite(server, owner, "not-an-address")).status).toBe(400);
      const extraField = await api(server, "/v1/team/invites", {
        method: "POST",
        headers: sessionHeaders(owner),
        json: { email: "friend@example.test", owner_user_id: "usr_other" },
      });
      expect(extraField.status).toBe(400);
      expect(mail.sent).toHaveLength(0);
    });

    it("answers 503 and stores nothing when mail is not configured", async () => {
      const server = await start();
      const owner = await teamOwner(server);
      const result = await invite(server, owner, "friend@example.test");
      expect(result.status).toBe(503);
      expect(result.body.error.code).toBe("email_not_configured");
      expect(await server.ctx.stores.teams.listInvites((await userOf(server, owner)).id, Date.now())).toEqual([]);
    });

    it("stores nothing when delivery fails", async () => {
      const server = await start({}, new FakeWorker(), {
        mailer: { configured: true, async send() { throw new MailDeliveryError(); } },
      });
      const owner = await teamOwner(server);
      const result = await invite(server, owner, "friend@example.test");
      expect(result.status).toBe(502);
      expect(await server.ctx.stores.teams.listInvites((await userOf(server, owner)).id, Date.now())).toEqual([]);
    });

    it("has the invite stored before the mail goes out, so a mailed link always works", async () => {
      const seenAtSend: number[] = [];
      let server: RunningServer | undefined;
      let ownerId = "";
      const mail = outbox();
      server = await start({}, new FakeWorker(), {
        mailer: {
          configured: true,
          async send(message) {
            if (server !== undefined && ownerId !== "") seenAtSend.push((await server.ctx.stores.teams.listInvites(ownerId, Date.now())).length);
            await mail.mailer.send(message);
          },
        },
      });
      const owner = await teamOwner(server);
      ownerId = (await userOf(server, owner)).id;
      expect((await invite(server, owner, "friend@example.test")).status).toBe(201);
      expect(seenAtSend).toEqual([1]);
    });

    it("answers the same for an address with an account and one without", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const existing = await verifiedAccount(server);
      const known = await invite(server, owner, existing.email);
      const unknown = await invite(server, owner, "nobody-here@example.test");
      expect(known.status).toBe(201);
      expect(unknown.status).toBe(201);
      expect(Object.keys(known.body.invite).sort()).toEqual(Object.keys(unknown.body.invite).sort());
      expect(Object.keys(known.body).sort()).toEqual(Object.keys(unknown.body).sort());
      expect(mail.sent).toHaveLength(2);
    });

    it("caps pending invites to the free seats, and a repeat invite replaces the old link", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const first = await verifiedAccount(server);
      expect((await invite(server, owner, first.email)).status).toBe(201);
      const oldToken = tokenFrom(mail.sent[0]?.text ?? "");
      expect((await invite(server, owner, "second@example.test")).status).toBe(201);
      const full = await invite(server, owner, "third@example.test");
      expect(full.status).toBe(409);
      expect(full.body.error.code).toBe("seats_full");
      expect(mail.sent).toHaveLength(2);

      // Inviting the same address again does not need another seat, and the first link stops working.
      expect((await invite(server, owner, first.email)).status).toBe(201);
      const newToken = tokenFrom(mail.sent[2]?.text ?? "");
      expect((await accept(server, first, oldToken)).status).toBe(400);
      expect((await accept(server, first, newToken)).status).toBe(200);

      const again = await invite(server, owner, first.email);
      expect(again.status).toBe(409);
      expect(again.body.error.code).toBe("already_in_team");

      // One member and one pending invite fill the two member seats. An extra seat makes room for one more.
      expect((await invite(server, owner, "third@example.test")).status).toBe(409);
      await server.ctx.stores.users.addExtraSeat((await userOf(server, owner)).id);
      expect((await invite(server, owner, "third@example.test")).status).toBe(201);
      expect((await me(server, owner)).body.team.owned.seats).toEqual({ total: 4, used: 2 });
    });

    it("rate-limits invite mail", async () => {
      const mail = outbox();
      const server = await start({ AUTH_MAIL_PER_IP_PER_HOUR: "1" }, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      expect((await invite(server, owner, "one@example.test")).status).toBe(201);
      const limited = await invite(server, owner, "two@example.test");
      expect(limited.status).toBe(429);
      expect(mail.sent).toHaveLength(1);
    });

    it("lets the owner revoke a pending invite, after which the link is dead", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const invitee = await verifiedAccount(server);
      const invited = await invite(server, owner, invitee.email);
      const token = tokenFrom(mail.sent[0]?.text ?? "");
      const revoked = await api(server, `/v1/team/invites/${invited.body.invite.id}`, { method: "DELETE", headers: sessionHeaders(owner) });
      expect(revoked.status).toBe(204);
      expect((await accept(server, invitee, token)).status).toBe(400);
      expect((await me(server, invitee)).body.team).toBeNull();
      expect((await api(server, `/v1/team/invites/${invited.body.invite.id}`, { method: "DELETE", headers: sessionHeaders(owner) })).status).toBe(404);
    });

    it("refuses a forwarded link: the signed-in address must be the invited one, and confirmed", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const invitee = await signUp(server);
      const stranger = await verifiedAccount(server);
      await invite(server, owner, invitee.email);
      const token = tokenFrom(mail.sent[0]?.text ?? "");

      const wrongPerson = await accept(server, stranger, token);
      expect(wrongPerson.status).toBe(403);
      expect(wrongPerson.body.error.code).toBe("forbidden");
      expect(wrongPerson.text).not.toContain(invitee.email);
      expect(wrongPerson.text).not.toContain(owner.email);

      const unverified = await accept(server, invitee, token);
      expect(unverified.status).toBe(403);
      expect(unverified.body.error.code).toBe("email_not_verified");
      expect((await me(server, invitee)).body.team).toBeNull();
      expect((await me(server, stranger)).body.team).toBeNull();

      // Neither refusal used the token up.
      await server.ctx.stores.users.markEmailVerified((await userOf(server, invitee)).id, Date.now());
      expect((await accept(server, invitee, token)).status).toBe(200);
    });

    it("refuses malformed, unknown and expired tokens alike", async () => {
      const mail = outbox();
      let skew = 0;
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer, now: () => Date.now() + skew });
      const owner = await teamOwner(server);
      const invitee = await verifiedAccount(server);
      await invite(server, owner, invitee.email);
      const token = tokenFrom(mail.sent[0]?.text ?? "");

      for (const bad of ["x", "a".repeat(43), `${token.slice(0, -1)}${token.endsWith("A") ? "B" : "A"}`]) {
        const result = await accept(server, invitee, bad);
        expect(result.status).toBe(400);
        expect(result.body.error.code).toBe("invalid_request");
      }
      expect((await api(server, "/v1/team/accept", { method: "POST", headers: sessionHeaders(invitee), json: {} })).status).toBe(400);

      skew = 7 * 86_400_000 + 1000;
      expect((await accept(server, invitee, token)).status).toBe(400);
      expect((await me(server, owner)).body.team.owned.invites).toEqual([]);
      skew = 0;
    });

    it("keeps a person in at most one team, and a Team owner out of other teams", async () => {
      const { server, mail, member } = await teamOfTwo();
      const otherOwner = await teamOwner(server);
      await invite(server, otherOwner, member.email);
      const second = await accept(server, member, tokenFrom(mail.sent.at(-1)?.text ?? ""));
      expect(second.status).toBe(409);
      expect(second.body.error.code).toBe("already_in_team");

      const thirdOwner = await teamOwner(server);
      await server.ctx.stores.users.markEmailVerified((await userOf(server, thirdOwner)).id, Date.now());
      await invite(server, otherOwner, thirdOwner.email);
      const ownerJoining = await accept(server, thirdOwner, tokenFrom(mail.sent.at(-1)?.text ?? ""));
      expect(ownerJoining.status).toBe(409);
      expect(ownerJoining.body.error.code).toBe("already_in_team");
      expect((await me(server, otherOwner)).body.team.owned.members).toEqual([]);
    });

    it("refuses an accept when the seat has gone, or the owner has left Team, without using the link", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const ownerId = (await userOf(server, owner)).id;
      const a = await verifiedAccount(server);
      const b = await verifiedAccount(server);
      const c = await verifiedAccount(server);
      await server.ctx.stores.users.addExtraSeat(ownerId);
      await join(server, mail, owner, a);
      await join(server, mail, owner, b);
      await invite(server, owner, c.email);
      const token = tokenFrom(mail.sent.at(-1)?.text ?? "");
      await server.ctx.stores.users.removeExtraSeat(ownerId);
      const full = await accept(server, c, token);
      expect(full.status).toBe(409);
      expect(full.body.error.code).toBe("seats_full");

      await server.ctx.stores.users.addExtraSeat(ownerId);
      await server.ctx.stores.users.setPlan(ownerId, "pro");
      expect((await accept(server, c, token)).status).toBe(400);
      await server.ctx.stores.users.setPlan(ownerId, "team");
      expect((await accept(server, c, token)).status).toBe(200);
    });

    it("gives the last seat to one of two people accepting at the same moment", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const ownerId = (await userOf(server, owner)).id;
      const first = await verifiedAccount(server);
      const a = await verifiedAccount(server);
      const b = await verifiedAccount(server);
      await server.ctx.stores.users.addExtraSeat(ownerId);
      await invite(server, owner, first.email);
      const firstToken = tokenFrom(mail.sent.at(-1)?.text ?? "");
      await invite(server, owner, a.email);
      const tokenA = tokenFrom(mail.sent.at(-1)?.text ?? "");
      await invite(server, owner, b.email);
      const tokenB = tokenFrom(mail.sent.at(-1)?.text ?? "");
      await server.ctx.stores.users.removeExtraSeat(ownerId);
      expect((await accept(server, first, firstToken)).status).toBe(200);
      const results = await Promise.all([accept(server, a, tokenA), accept(server, b, tokenB)]);
      expect(results.map((result) => result.status).sort()).toEqual([200, 409]);
      expect((await me(server, owner)).body.team.owned.members).toHaveLength(2);
    });
  });

  describe("pooled credits", () => {
    it("pays a member's run from the owner's allowance and gives it the Team length limit", async () => {
      const { server, worker, owner, member } = await teamOfTwo();
      const done = await transcribe(server, member, "pool0000001");
      expect(done.status).toBe(200);
      await eventually(async () => (await usedBy(server, owner)) === 1);
      expect(await usedBy(server, member)).toBe(0);
      expect(worker.requests[0]?.maxSeconds).toBe(Math.min(server.ctx.config.mediaMaxSeconds, TEAM.maxVideoSeconds));
      expect(worker.requests[0]?.maxSeconds).toBeGreaterThan(FREE.maxVideoSeconds);
      // Both people see the same pool.
      expect((await me(server, member)).body.credits).toMatchObject({ used: 1, remaining: TEAM.monthlyCredits - 1 });
      expect((await me(server, owner)).body.credits).toMatchObject({ used: 1, remaining: TEAM.monthlyCredits - 1 });
    });

    it("never refuses a member because their own free allowance is spent, and spends the owner's pack credits", async () => {
      const { server, owner, member } = await teamOfTwo();
      const memberId = (await userOf(server, member)).id;
      const ownerId = (await userOf(server, owner)).id;
      const now = server.ctx.now();
      // The member's own month is used up.
      await server.ctx.stores.ledger.reserve({
        userId: memberId, jobId: "job_own", runKey: "run_own", period: periodKey(now), credits: FREE.monthlyCredits, allowance: FREE.monthlyCredits, now,
      });
      expect((await transcribe(server, member, "pool0000002")).status).toBe(200);

      // The team's month is used up too, so the owner's pack credits pay.
      const fill = { userId: ownerId, jobId: "job_fill", runKey: "run_fill", period: periodKey(now), now };
      await server.ctx.stores.ledger.reserve({ ...fill, credits: 1, allowance: TEAM.monthlyCredits });
      await server.ctx.stores.ledger.settle({ ...fill, reserved: 1, charged: TEAM.monthlyCredits - 1 });
      await eventually(async () => (await usedBy(server, owner)) === TEAM.monthlyCredits);
      const empty = await transcribe(server, member, "pool0000003");
      expect(empty.status).toBe(402);
      await server.ctx.stores.users.addBonusCredits(ownerId, 5);
      expect((await transcribe(server, member, "pool0000003")).status).toBe(200);
      await eventually(async () => (await userOf(server, owner)).bonusCredits === 4);
      expect((await userOf(server, member)).bonusCredits).toBe(0);
    });

    it("lets a teammate join an identical live job instead of paying twice", async () => {
      const mail = outbox();
      const worker = new FakeWorker(() => delay(200, transcriptFixture()));
      const server = await start({ TOOL_WAIT_MS: "20" }, worker, { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const member = await verifiedAccount(server);
      await join(server, mail, owner, member);
      const outsider = await verifiedAccount(server);

      const first = await transcribe(server, member, "dedupe00001");
      const second = await transcribe(server, owner, "dedupe00001");
      const third = await transcribe(server, outsider, "dedupe00001");
      expect(first.status).toBe(202);
      expect(second.body.job_id).toBe(first.body.job_id);
      expect(third.body.job_id).not.toBe(first.body.job_id);
      await eventually(async () => (await usedBy(server, owner)) === 1 && (await usedBy(server, outsider)) === 1);
      expect(worker.requests).toHaveLength(2);
    });

    it("settles a run against the pool when the member is removed while it is running", async () => {
      const mail = outbox();
      let release: () => void = () => undefined;
      const gate = new Promise<void>((resolve) => (release = resolve));
      const worker = new FakeWorker(async () => {
        await gate;
        return transcriptFixture();
      });
      const server = await start({ TOOL_WAIT_MS: "20" }, worker, { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const member = await verifiedAccount(server);
      await join(server, mail, owner, member);

      const started = await transcribe(server, member, "midflight01");
      expect(started.status).toBe(202);
      expect(await usedBy(server, owner)).toBe(1);

      const memberRow = (await me(server, owner)).body.team.owned.members[0];
      const removed = await api(server, `/v1/team/members/${memberRow.id}`, { method: "DELETE", headers: sessionHeaders(owner) });
      expect(removed.status).toBe(204);
      release();

      const jobId = started.body.job_id as string;
      await eventually(async () => (await api(server, `/v1/transcriptions/${jobId}`, { headers: { cookie: member.cookie } })).status === 200);
      // The hold was the team's, so the charge is the team's. The removed member pays nothing for it.
      await eventually(async () => (await usedBy(server, owner)) === 1);
      expect(await usedBy(server, member)).toBe(0);
      // It stays readable by its creator and in the team's library.
      expect(await libraryIds(server, owner)).toContain(jobId);
      expect(await libraryIds(server, member)).toContain(jobId);
    });

    it("does not charge the operator's runs to a team", async () => {
      const { server, owner, member } = await teamOfTwo();
      await setOperator(server.ctx.stores, (await userOf(server, member)).id);
      expect((await transcribe(server, member, "operator001")).status).toBe(200);
      await eventually(async () => (await usedBy(server, member)) === 1);
      expect(await usedBy(server, owner)).toBe(0);
    });
  });

  describe("shared library", () => {
    it("lets everyone in the team list, read and export each other's transcriptions, and nobody outside", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const a = await verifiedAccount(server);
      const b = await verifiedAccount(server);
      const outsider = await verifiedAccount(server);
      // What the member made before joining stays private to them.
      const before = (await transcribe(server, a, "library0000")).body.job_id as string;
      await join(server, mail, owner, a);
      await join(server, mail, owner, b);

      const byMember = (await transcribe(server, a, "library0001")).body.job_id as string;
      const byOwner = (await transcribe(server, owner, "library0002")).body.job_id as string;

      for (const person of [owner, a, b]) {
        const ids = await libraryIds(server, person);
        expect(ids).toContain(byMember);
        expect(ids).toContain(byOwner);
        for (const id of [byMember, byOwner]) {
          expect((await api(server, `/v1/transcriptions/${id}`, { headers: { cookie: person.cookie } })).status).toBe(200);
          // A member on the Free plan exports every format, as the Team plan does.
          const srt = await api(server, `/v1/transcriptions/${id}/export?format=srt`, { headers: { cookie: person.cookie } });
          expect(srt.status).toBe(200);
        }
      }
      expect(await libraryIds(server, a)).toContain(before);
      expect(await libraryIds(server, owner)).not.toContain(before);
      expect((await api(server, `/v1/transcriptions/${before}`, { headers: { cookie: owner.cookie } })).status).toBe(404);

      expect(await libraryIds(server, outsider)).toEqual([]);
      for (const id of [byMember, byOwner]) {
        expect((await api(server, `/v1/transcriptions/${id}`, { headers: { cookie: outsider.cookie } })).status).toBe(404);
        expect((await api(server, `/v1/transcriptions/${id}/export?format=txt`, { headers: { cookie: outsider.cookie } })).status).toBe(404);
        expect((await api(server, `/v1/transcriptions/${id}`, { method: "DELETE", headers: sessionHeaders(outsider) })).status).toBe(404);
        expect((await api(server, `/v1/transcriptions/${id}`)).status).toBe(404);
      }
    });

    it("lets a member delete their own, and the owner delete any, but not a teammate delete another's", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const a = await verifiedAccount(server);
      const b = await verifiedAccount(server);
      await join(server, mail, owner, a);
      await join(server, mail, owner, b);
      const first = (await transcribe(server, a, "delete00001")).body.job_id as string;
      const second = (await transcribe(server, a, "delete00002")).body.job_id as string;
      const ownerJob = (await transcribe(server, owner, "delete00003")).body.job_id as string;

      const teammate = await api(server, `/v1/transcriptions/${first}`, { method: "DELETE", headers: sessionHeaders(b) });
      expect(teammate.status).toBe(403);
      expect(teammate.body.error.code).toBe("forbidden");
      expect((await api(server, `/v1/transcriptions/${ownerJob}`, { method: "DELETE", headers: sessionHeaders(a) })).status).toBe(403);
      expect(await libraryIds(server, owner)).toEqual(expect.arrayContaining([first, ownerJob]));

      expect((await api(server, `/v1/transcriptions/${first}`, { method: "DELETE", headers: sessionHeaders(a) })).status).toBe(204);
      expect((await api(server, `/v1/transcriptions/${second}`, { method: "DELETE", headers: sessionHeaders(owner) })).status).toBe(204);
      expect(await libraryIds(server, a)).toEqual([ownerJob]);
    });
  });

  describe("leaving and removal", () => {
    it("puts a removed member back on their own plan and credits at once", async () => {
      const { server, worker, owner, member } = await teamOfTwo();
      const mine = (await transcribe(server, member, "removal0001")).body.job_id as string;
      const theirs = (await transcribe(server, owner, "removal0002")).body.job_id as string;
      await eventually(async () => (await usedBy(server, owner)) === 2);

      const row = (await me(server, owner)).body.team.owned.members[0];
      expect((await api(server, `/v1/team/members/${row.id}`, { method: "DELETE", headers: sessionHeaders(owner) })).status).toBe(204);

      const after = await me(server, member);
      expect(after.body.team).toBeNull();
      expect(after.body.credits).toMatchObject({ allowance: FREE.monthlyCredits, used: 0 });
      expect((await me(server, owner)).body.team.owned).toMatchObject({ seats: { total: 3, used: 1 }, members: [] });

      // Their own transcription stays theirs, and stays in the team's library. The rest of the library is gone for them.
      expect(await libraryIds(server, member)).toEqual([mine]);
      expect(await libraryIds(server, owner)).toEqual(expect.arrayContaining([mine, theirs]));
      expect((await api(server, `/v1/transcriptions/${theirs}`, { headers: { cookie: member.cookie } })).status).toBe(404);
      expect((await api(server, `/v1/transcriptions/${theirs}/export?format=txt`, { headers: { cookie: member.cookie } })).status).toBe(404);
      // Team export formats are gone with the membership.
      const srt = await api(server, `/v1/transcriptions/${mine}/export?format=srt`, { headers: { cookie: member.cookie } });
      expect(srt.status).toBe(403);
      expect(srt.body.error.code).toBe("plan_required");

      // New work is theirs alone: their credits, their plan's length limit, and no joining the team's jobs.
      const next = await transcribe(server, member, "removal0002");
      expect(next.status).toBe(200);
      expect(next.body.job_id).not.toBe(theirs);
      await eventually(async () => (await usedBy(server, member)) === 1);
      expect(await usedBy(server, owner)).toBe(2);
      expect(worker.requests.at(-1)?.maxSeconds).toBe(Math.min(server.ctx.config.mediaMaxSeconds, FREE.maxVideoSeconds));
      expect(await libraryIds(server, owner)).not.toContain(next.body.job_id);
    });

    it("lets a member leave, and only a member", async () => {
      const { server, owner, member } = await teamOfTwo();
      const ownerLeaving = await api(server, "/v1/team/leave", { method: "POST", headers: sessionHeaders(owner) });
      expect(ownerLeaving.status).toBe(404);
      expect((await me(server, owner)).body.team.owned.members).toHaveLength(1);

      expect((await api(server, "/v1/team/leave", { method: "POST", headers: sessionHeaders(member) })).status).toBe(204);
      expect((await me(server, member)).body.team).toBeNull();
      expect((await me(server, member)).body.credits.allowance).toBe(FREE.monthlyCredits);
      expect((await me(server, owner)).body.team.owned.members).toEqual([]);
      expect((await api(server, "/v1/team/leave", { method: "POST", headers: sessionHeaders(member) })).status).toBe(404);
    });

    it("lets a removed person be invited again", async () => {
      const { server, mail, owner, member } = await teamOfTwo();
      await api(server, "/v1/team/leave", { method: "POST", headers: sessionHeaders(member) });
      await join(server, mail, owner, member);
      expect((await me(server, member)).body.team.member_of.active).toBe(true);
    });
  });

  describe("authorization", () => {
    it("lets an owner act only on their own team", async () => {
      const { server, mail, owner, member } = await teamOfTwo();
      const rival = await teamOwner(server);
      const row = (await me(server, owner)).body.team.owned.members[0];
      const pending = await invite(server, owner, "pending@example.test");
      expect(mail.sent.length).toBeGreaterThan(0);

      expect((await api(server, `/v1/team/members/${row.id}`, { method: "DELETE", headers: sessionHeaders(rival) })).status).toBe(404);
      expect((await api(server, `/v1/team/invites/${pending.body.invite.id}`, { method: "DELETE", headers: sessionHeaders(rival) })).status).toBe(404);
      // A member cannot manage the team they are in.
      expect((await api(server, `/v1/team/members/${row.id}`, { method: "DELETE", headers: sessionHeaders(member) })).status).toBe(404);
      expect((await api(server, `/v1/team/invites/${pending.body.invite.id}`, { method: "DELETE", headers: sessionHeaders(member) })).status).toBe(404);
      const memberInvite = await invite(server, member, "friend@example.test");
      expect(memberInvite.status).toBe(403);
      expect(memberInvite.body.error.code).toBe("plan_required");

      const still = (await me(server, owner)).body.team.owned;
      expect(still.members).toHaveLength(1);
      expect(still.invites).toHaveLength(1);
      // The rival sees their own empty team, not this one.
      expect((await api(server, "/v1/team", { headers: { cookie: rival.cookie } })).body.team.owned).toMatchObject({ members: [], invites: [] });
    });

    it("keeps a member away from the owner's billing, add-ons and API keys", async () => {
      const { server, owner, member } = await teamOfTwo();
      const memberMe = await me(server, member);
      expect(memberMe.body.plan).toBe("free");
      expect(memberMe.body.seats).toEqual({ included: 1, extra: 0 });
      expect(memberMe.body.team.owned).toBeNull();

      // The member's key list is their own (empty) one, never the owner's.
      const ownerKey = await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(owner) });
      expect(ownerKey.status).toBe(201);
      const listKeys = await api(server, "/v1/api-keys", { headers: { cookie: member.cookie } });
      expect(listKeys.body).toEqual({ items: [] });
      expect((await api(server, `/v1/api-keys/${ownerKey.body.id}`, { method: "DELETE", headers: sessionHeaders(member) })).status).toBe(404);
      const makeKey = await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(member) });
      expect(makeKey.status).toBe(403);
      expect(makeKey.body.error.code).toBe("plan_required");

      const seat = await api(server, "/v1/checkout", { method: "POST", headers: sessionHeaders(member), json: { addon: "seat" } });
      expect(seat.status).toBe(403);
      expect((await userOf(server, owner)).extraSeats).toBe(0);

      // A pack would land on the member's own account, which the pool never draws from.
      const pack = await api(server, "/v1/checkout", { method: "POST", headers: sessionHeaders(member), json: { addon: "pack_500" } });
      expect(pack.status).toBe(403);
      expect(pack.body.error.message).toContain("team owner");

      // The owner's key still acts as the owner.
      const viaKey = await api(server, "/v1/me", { headers: { authorization: `Bearer ${ownerKey.body.key}` } });
      expect(viaKey.body.email).toBe(owner.email);
    });

    it("ignores every attempt by a free account to claim a team through a request body", async () => {
      const mail = outbox();
      const worker = new FakeWorker();
      const server = await start({}, worker, { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const ownerId = (await userOf(server, owner)).id;
      const free = await verifiedAccount(server);

      for (const extra of [{ plan: "team" }, { billingUserId: ownerId }, { billing_user_id: ownerId }, { teamOwnerId: ownerId }, { team_owner_id: ownerId }, { owner_user_id: ownerId }]) {
        const tried = await transcribe(server, free, "selfgrant01", extra);
        expect(tried.status, JSON.stringify(extra)).toBe(400);
      }
      for (const json of [{ token: "x", owner_user_id: ownerId }, { token: "x", member_user_id: ownerId }, { owner_user_id: ownerId }]) {
        expect((await api(server, "/v1/team/accept", { method: "POST", headers: sessionHeaders(free), json })).status).toBe(400);
      }
      expect((await api(server, "/v1/team/leave", { method: "POST", headers: sessionHeaders(free), json: { owner_user_id: ownerId } })).status).toBe(404);
      // A header or query naming the team changes nothing either.
      const honest = await api(server, `/v1/transcriptions?team_owner_id=${ownerId}`, {
        method: "POST",
        headers: { ...sessionHeaders(free), "x-team-owner-id": ownerId, "x-billing-user-id": ownerId },
        json: { url: sampleUrl("selfgrant02") },
      });
      expect(honest.status).toBe(200);
      await eventually(async () => (await usedBy(server, free)) === 1);
      expect(await usedBy(server, owner)).toBe(0);
      expect(worker.requests.at(-1)?.maxSeconds).toBe(Math.min(server.ctx.config.mediaMaxSeconds, FREE.maxVideoSeconds));
      expect(await libraryIds(server, owner)).toEqual([]);
      const mine = await me(server, free);
      expect(mine.body.team).toBeNull();
      expect(mine.body.credits.allowance).toBe(FREE.monthlyCredits);
    });
  });

  describe("downgrade and seat limits", () => {
    it("stops members drawing on the pool the moment the owner leaves Team, and resumes if they return", async () => {
      const { server, owner, member } = await teamOfTwo();
      const ownerId = (await userOf(server, owner)).id;
      const shared = (await transcribe(server, owner, "downgrade01")).body.job_id as string;
      expect(await libraryIds(server, member)).toContain(shared);

      await server.ctx.stores.users.setPlan(ownerId, "pro");
      const memberMe = await me(server, member);
      expect(memberMe.body.team).toEqual({
        role: "member",
        owned: null,
        member_of: { owner_email: owner.email, joined_at: expect.any(String), active: false },
      });
      expect(memberMe.body.credits.allowance).toBe(FREE.monthlyCredits);
      // The former owner still sees who is in the team, with no seats, so they can clear it.
      const paused = (await me(server, owner)).body.team;
      expect(paused.role).toBe("owner");
      expect(paused.owned.seats).toEqual({ total: 0, used: 2 });
      expect(paused.owned.members).toEqual([{ id: expect.any(String), email: member.email, joined_at: expect.any(String), status: "over_limit" }]);
      expect((await invite(server, owner, "late@example.test")).status).toBe(403);
      expect(await libraryIds(server, member)).not.toContain(shared);
      expect((await api(server, `/v1/transcriptions/${shared}`, { headers: { cookie: member.cookie } })).status).toBe(404);
      const usedBefore = await usedBy(server, owner);
      expect((await transcribe(server, member, "downgrade02")).status).toBe(200);
      await eventually(async () => (await usedBy(server, member)) === 1);
      expect(await usedBy(server, owner)).toBe(usedBefore);

      // The membership row is kept, so nothing has to be redone when the owner is on Team again.
      await server.ctx.stores.users.setPlan(ownerId, "team");
      expect((await me(server, member)).body.team.member_of.active).toBe(true);
      expect((await me(server, member)).body.credits.allowance).toBe(TEAM.monthlyCredits);
      expect(await libraryIds(server, member)).toContain(shared);
      expect((await me(server, owner)).body.team.owned.members).toHaveLength(1);
    });

    it("keeps the earliest members inside the seat count and shows the owner who is over it", async () => {
      const mail = outbox();
      const server = await start({}, new FakeWorker(), { mailer: mail.mailer });
      const owner = await teamOwner(server);
      const ownerId = (await userOf(server, owner)).id;
      await server.ctx.stores.users.addExtraSeat(ownerId);
      const people: AccountSession[] = [];
      for (let i = 0; i < 3; i += 1) {
        const person = await verifiedAccount(server);
        await join(server, mail, owner, person);
        people.push(person);
        await delay(5, undefined);
      }
      const [first, second, third] = people as [AccountSession, AccountSession, AccountSession];
      expect((await me(server, owner)).body.team.owned.seats).toEqual({ total: 4, used: 4 });

      // The extra seat is cancelled.
      await server.ctx.stores.users.removeExtraSeat(ownerId);
      const owned = (await me(server, owner)).body.team.owned;
      expect(owned.seats).toEqual({ total: 3, used: 4 });
      expect(owned.members.map((row: { email: string; status: string }) => [row.email, row.status])).toEqual([
        [first.email, "active"],
        [second.email, "active"],
        [third.email, "over_limit"],
      ]);
      expect((await me(server, third)).body.team.member_of.active).toBe(false);
      expect((await me(server, third)).body.credits.allowance).toBe(FREE.monthlyCredits);
      expect((await me(server, second)).body.credits.allowance).toBe(TEAM.monthlyCredits);
      expect((await transcribe(server, third, "overcap0001")).status).toBe(200);
      await eventually(async () => (await usedBy(server, third)) === 1);
      expect(await usedBy(server, owner)).toBe(0);
      // No invite goes out while the team is over its seats.
      expect((await invite(server, owner, "extra@example.test")).status).toBe(409);

      // Removing someone inside the count brings the next person in.
      await api(server, `/v1/team/members/${owned.members[0].id}`, { method: "DELETE", headers: sessionHeaders(owner) });
      expect((await me(server, third)).body.team.member_of.active).toBe(true);
      expect((await me(server, third)).body.credits.allowance).toBe(TEAM.monthlyCredits);
      expect((await me(server, owner)).body.team.owned.seats).toEqual({ total: 3, used: 3 });
    });
  });

  describe("account deletion", () => {
    it("frees the seat when a member deletes their account", async () => {
      const { server, owner, member } = await teamOfTwo();
      const memberId = (await userOf(server, member)).id;
      expect((await api(server, "/v1/me", { method: "DELETE", headers: sessionHeaders(member) })).status).toBe(204);
      expect(await server.ctx.stores.teams.membershipOf(memberId)).toBeUndefined();
      expect((await me(server, owner)).body.team.owned).toMatchObject({ seats: { total: 3, used: 1 }, members: [] });
    });

    it("ends the team when the owner deletes their account: members fall back, invites die", async () => {
      const { server, mail, owner, member } = await teamOfTwo();
      const ownerId = (await userOf(server, owner)).id;
      const memberId = (await userOf(server, member)).id;
      const waiting = await verifiedAccount(server);
      await invite(server, owner, waiting.email);
      const token = tokenFrom(mail.sent.at(-1)?.text ?? "");
      const mine = (await transcribe(server, member, "ownergone01")).body.job_id as string;

      expect((await api(server, "/v1/me", { method: "DELETE", headers: sessionHeaders(owner) })).status).toBe(204);
      expect(await server.ctx.stores.teams.membershipOf(memberId)).toBeUndefined();
      expect(await server.ctx.stores.teams.listMembers(ownerId)).toEqual([]);
      expect(await server.ctx.stores.teams.listInvites(ownerId, Date.now())).toEqual([]);
      expect((await accept(server, waiting, token)).status).toBe(400);
      const after = await me(server, member);
      expect(after.body.team).toBeNull();
      expect(after.body.credits.allowance).toBe(FREE.monthlyCredits);
      // The member's own transcription survives the owner's account.
      expect(await libraryIds(server, member)).toEqual([mine]);
      expect((await transcribe(server, member, "ownergone02")).status).toBe(200);
    });
  });
});
