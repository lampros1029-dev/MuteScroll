import { randomUUID } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";

import { isAuthToken, newAuthToken } from "../accounts/auth-tokens.js";
import { normalizeEmail } from "../accounts/email.js";
import { hashSecret, safeEqual } from "../accounts/secrets.js";
import type { AppContext } from "../context.js";
import { clientKeyFor } from "../http/client-key.js";
import { sendJson } from "../http/respond.js";
import { MailDeliveryError, MailNotConfiguredError } from "../mail/gmail.js";
import { memberSeats } from "../teams/access.js";
import { inviteView, teamView } from "../teams/view.js";
import { objectBody, readJsonRequest, requiredString } from "./body.js";
import { ApiError } from "./errors.js";
import { rateLimited } from "./failures.js";
import { identify, requireAccount, requireCsrf, type AccountRequester } from "./identity.js";
import { sendNoContent } from "./send.js";

const INVITE_TTL_MS = 7 * 24 * 60 * 60 * 1000;

/**
 * Every team route acts for the signed-in web session only. The team is always the session user's
 * own: no route reads an owner or user id from the request.
 */

/** GET /v1/team: the caller's team as an owner, as a member, or null. */
export async function getTeam(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = requireAccount(await identify(req, res, ctx, { allowSession: true }));
  if (!account.cookieAuth) throw websiteOnly();
  sendJson(res, 200, { team: await teamView(ctx.stores, account.user, ctx.now()) });
}

/**
 * POST /v1/team/invites {email}. Team owners only. The answer is the same whether or not the address
 * has an account. Missing mail setup is 503 and nothing is stored, so no invite is claimed as sent.
 */
export async function createTeamInvite(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  const owner = account.user;
  if (owner.plan !== "team") throw new ApiError(403, "plan_required", "Team members are available on the Team plan.");
  if (!ctx.mailer.configured) throw emailNotConfigured();
  const body = objectBody(await readJsonRequest(req, ctx.config.jsonMaxBodyBytes), ["email"]);
  const email = normalizeEmail(requiredString(body, "email", 320));
  if (email === null) throw new ApiError(400, "invalid_request", "Enter a valid email address.");
  if (email === owner.email) throw new ApiError(400, "invalid_request", "This is your own address. You are already in the team.");

  const members = await ctx.stores.teams.listMembers(owner.id);
  for (const member of members) {
    const person = await ctx.stores.users.findById(member.memberUserId);
    if (person?.email === email) throw new ApiError(409, "already_in_team", "This person is already in your team.");
  }
  // A new invite to the same address replaces the old one, so that one does not count twice.
  const pending = (await ctx.stores.teams.listInvites(owner.id, ctx.now())).filter((invite) => invite.email !== email);
  if (members.length + pending.length >= memberSeats(owner)) {
    throw new ApiError(409, "seats_full", "Every seat is in use or has a pending invite. Remove a member or revoke an invite first.");
  }

  limitInvites(req, ctx, owner.id);
  const token = newAuthToken();
  const invite = {
    id: `tinv_${randomUUID()}`,
    tokenHash: hashSecret(token),
    ownerUserId: owner.id,
    email,
    createdAt: ctx.now(),
    expiresAt: ctx.now() + INVITE_TTL_MS,
  };
  // Stored first, so a mailed link always has a row behind it. A failed send takes the row back.
  await ctx.stores.teams.saveInvite(invite);
  try {
    await ctx.mailer.send({
      to: email,
      subject: "You are invited to a MuteScroll team",
      text: `${owner.email} invited you to their MuteScroll team.\n\nJoin the team:\n${ctx.config.webOrigin}/team/join?token=${encodeURIComponent(token)}\n\nSign in with ${email} to accept. This link works once and expires in 7 days.\nIf you did not expect this, you can ignore it.\n`,
    });
  } catch (error) {
    await ctx.stores.teams.removeInvite(owner.id, invite.id).catch(() => undefined);
    if (error instanceof MailNotConfiguredError) throw emailNotConfigured();
    if (error instanceof MailDeliveryError) throw new ApiError(502, "unavailable", "Email could not be sent. Try again in a few minutes.");
    throw error;
  }
  sendJson(res, 201, { invite: inviteView(invite) });
}

/** DELETE /v1/team/invites/:id. Revokes one of the caller's own pending invites. */
export async function revokeTeamInvite(req: IncomingMessage, res: ServerResponse, ctx: AppContext, id: string): Promise<void> {
  const account = await webSession(req, res, ctx);
  if (!(await ctx.stores.teams.removeInvite(account.user.id, id))) {
    throw new ApiError(404, "not_found", "No pending invite with that id exists for this team.");
  }
  sendNoContent(res);
}

/** DELETE /v1/team/members/:id. Removes a member of the caller's own team. Their pooled access ends at once. */
export async function removeTeamMember(req: IncomingMessage, res: ServerResponse, ctx: AppContext, id: string): Promise<void> {
  const account = await webSession(req, res, ctx);
  if (!(await ctx.stores.teams.removeMember(account.user.id, id))) {
    throw new ApiError(404, "not_found", "No member with that id exists in this team.");
  }
  sendNoContent(res);
}

/**
 * POST /v1/team/accept {token}. The signed-in account must have the invited address, and that address
 * must be confirmed: a forwarded link is useless to anyone else. Only a successful join uses the token.
 */
export async function acceptTeamInvite(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  const user = account.user;
  const body = objectBody(await readJsonRequest(req, ctx.config.jsonMaxBodyBytes), ["token"]);
  const token = requiredString(body, "token", 80);
  if (!isAuthToken(token)) throw invalidInvite();
  const tokenHash = hashSecret(token);
  const invite = await ctx.stores.teams.findInvite(tokenHash, ctx.now());
  if (invite === undefined) throw invalidInvite();
  if (!safeEqual(invite.email, user.email)) {
    throw new ApiError(403, "forbidden", "This invite was sent to a different email address. Sign in with that address to accept it.");
  }
  if (user.emailVerifiedAt === null) {
    throw new ApiError(403, "email_not_verified", "Confirm your email address first, then open the invite link again.");
  }
  if (user.plan === "team") {
    throw new ApiError(409, "already_in_team", "This account has its own Team plan, so it cannot join another team.");
  }
  const owner = await ctx.stores.users.findById(invite.ownerUserId);
  if (owner === undefined || owner.plan !== "team") throw invalidInvite();

  const result = await ctx.stores.teams.acceptInvite({
    tokenHash,
    id: `tm_${randomUUID()}`,
    memberUserId: user.id,
    maxMembers: memberSeats(owner),
    now: ctx.now(),
  });
  switch (result) {
    case "joined":
      return sendJson(res, 200, { team: await teamView(ctx.stores, user, ctx.now()) });
    case "invalid":
      throw invalidInvite();
    case "full":
      throw new ApiError(409, "seats_full", "This team has no free seat. Ask the team owner to make room.");
    case "already_member":
      throw new ApiError(409, "already_in_team", "You are already in a team. Leave it before joining another.");
    default: {
      const unreachable: never = result;
      throw new Error(`Unhandled accept result: ${String(unreachable)}`);
    }
  }
}

/** POST /v1/team/leave. Ends the caller's own membership. They are back on their own plan at once. */
export async function leaveTeam(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  if (!(await ctx.stores.teams.leave(account.user.id))) throw new ApiError(404, "not_found", "This account is not a member of a team.");
  sendNoContent(res);
}

async function webSession(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<AccountRequester> {
  const account = requireAccount(await identify(req, res, ctx, { allowSession: true }));
  if (!account.cookieAuth) throw websiteOnly();
  requireCsrf(req, account);
  return account;
}

/** Invite mail counts against the sender's address like other account mail, and against the owner. */
function limitInvites(req: IncomingMessage, ctx: AppContext, ownerUserId: string): void {
  const clientKey = clientKeyFor(req, ctx.config.trustProxy, ctx.config.clientIpHeader);
  for (const key of [clientKey, `team-invite:${ownerUserId}`]) {
    const limit = ctx.mailLimiter.hit(key);
    if (!limit.allowed) throw rateLimited(ctx, { kind: "anonymous", clientKey }, limit.retryAfterMs);
  }
}

function websiteOnly(): ApiError {
  return new ApiError(403, "forbidden", "Teams are managed from the signed-in website.");
}

function emailNotConfigured(): ApiError {
  return new ApiError(503, "email_not_configured", "Email is not configured.");
}

function invalidInvite(): ApiError {
  return new ApiError(400, "invalid_request", "This invite link is not valid or has expired.");
}
