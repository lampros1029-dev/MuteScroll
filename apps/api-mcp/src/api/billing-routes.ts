import type { IncomingMessage, ServerResponse } from "node:http";

import { PaddleApiError } from "../billing/paddle-client.js";
import type { AddonKey, BillingInterval, CatalogPlan, DiscountRefusal } from "../billing/provider.js";
import { BillingCustomerMissingError, BillingNotConfiguredError, DiscountRefusedError } from "../billing/provider.js";
import type { AppContext } from "../context.js";
import { sendJson } from "../http/respond.js";
import { deleteAccountData } from "../accounts/delete-account.js";
import { clearedSessionCookies } from "../http/cookies.js";
import { objectBody, readJsonRequest, requiredString } from "./body.js";
import { logEvent } from "../log.js";
import { resolveTeamAccess } from "../teams/access.js";
import { ApiError } from "./errors.js";
import { identify, requireAccount, requireCsrf, type AccountRequester } from "./identity.js";

/** POST /v1/checkout. Session and CSRF. Returns the Paddle checkout URL. */
export async function checkout(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  const body = objectBody(await readJsonRequest(req, ctx.config.jsonMaxBodyBytes), ["plan", "interval", "addon"]);
  if (body["addon"] !== undefined) {
    if (body["plan"] !== undefined || body["interval"] !== undefined) {
      throw new ApiError(400, "invalid_request", "Send either a plan or an add-on, not both.");
    }
    const addon = addonKey(requiredString(body, "addon", 32));
    if (addon === undefined) throw new ApiError(400, "invalid_request", "addon must be pack_500, pack_2000, or seat.");
    if (addon === "seat" && account.user.plan !== "team") {
      throw new ApiError(403, "forbidden", "Extra seats are available on Team.");
    }
    if (addon !== "seat") {
      // A pack bought by a member would land on their own account, where the team's pool never draws from it.
      const access = await resolveTeamAccess(ctx.stores, account.user);
      if (access.teamOwnerId !== null && access.teamOwnerId !== account.user.id) {
        throw new ApiError(403, "forbidden", "Your credits come from your team. The team owner adds credit packs.");
      }
    }
    const url = await openAddon(ctx, { userId: account.user.id, email: account.user.email, addon });
    sendJson(res, 200, { url });
    return;
  }
  const plan = catalogPlan(requiredString(body, "plan", 32));
  const interval = billingInterval(requiredString(body, "interval", 16));
  if (plan === undefined || interval === undefined) {
    throw new ApiError(400, "invalid_request", "plan must be creator, pro, team or founding, and interval must be month or year.");
  }
  try {
    const url = await openCheckout(ctx, { userId: account.user.id, email: account.user.email, plan, interval });
    sendJson(res, 200, { url });
  } catch (error) {
    if (error instanceof DiscountRefusedError) throw foundingRefused(error.reason);
    throw error;
  }
}

/** The Founding Pass button cannot use its discount. */
function foundingRefused(reason: DiscountRefusal): ApiError {
  switch (reason) {
    case "used_up":
      return new ApiError(409, "promo_used_up", "All 100 Founding Passes are taken. Pro billed yearly is still available.");
    case "expired":
    case "not_found":
    case "not_applicable":
    case "payment_started":
      // The configured discount is expired, archived or not for Pro yearly. That needs the operator.
      logEvent("billing.founding_discount_refused", { reason });
      return billingNotConfigured();
    default: {
      const neverReason: never = reason;
      return neverReason;
    }
  }
}

/** POST /v1/billing/portal. Session and CSRF. The in-memory provider never returns a URL. */
export async function billingPortal(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  if (ctx.billingProvider.kind === "fake") throw billingNotConfigured();
  try {
    const portal = await ctx.billingProvider.createPortalSession(account.user.id);
    if (!portal.url.startsWith("https://")) throw billingNotConfigured();
    sendJson(res, 200, { url: portal.url });
  } catch (error) {
    throw billingFailure(error);
  }
}

/** DELETE /v1/me. Session and CSRF. Cancels a real Paddle subscription, then deletes local state. */
export async function deleteAccount(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  await cancelLinkedSubscription(ctx, account.user.id);
  const removed = await deleteAccountData(ctx.stores, account.user.id);
  if (!removed) throw new ApiError(404, "not_found", "This account has already been deleted.");
  res.writeHead(204, { "cache-control": "no-store", "set-cookie": clearedSessionCookies(ctx.config.secureCookies) });
  res.end();
}

async function openAddon(
  ctx: AppContext,
  input: { readonly userId: string; readonly email: string; readonly addon: AddonKey },
): Promise<string> {
  if (ctx.billingProvider.kind === "fake") throw billingNotConfigured();
  try {
    const session = await ctx.billingProvider.createAddonCheckout(input);
    if (session.url === null || !session.url.startsWith("https://")) throw billingNotConfigured();
    return session.url;
  } catch (error) {
    throw billingFailure(error);
  }
}

/** Opens a plan checkout and returns its address. `promo-routes` also uses it, for a code sent with no open checkout. */
export async function openCheckout(
  ctx: AppContext,
  input: { readonly userId: string; readonly email: string; readonly plan: CatalogPlan; readonly interval: BillingInterval },
): Promise<string> {
  if (ctx.billingProvider.kind === "fake") throw billingNotConfigured();
  try {
    const session = await ctx.billingProvider.createCheckout(input);
    if (session.url === null || !session.url.startsWith("https://")) throw billingNotConfigured();
    return session.url;
  } catch (error) {
    // The caller words a refused discount: the button and the typed code say different things.
    if (error instanceof DiscountRefusedError) throw error;
    throw billingFailure(error);
  }
}

async function cancelLinkedSubscription(ctx: AppContext, userId: string): Promise<void> {
  switch (ctx.billingProvider.kind) {
    case "fake":
      return;
    case "paddle":
      try {
        await ctx.billingProvider.cancelSubscriptions(userId);
      } catch (error) {
        if (error instanceof PaddleApiError) {
          throw new ApiError(502, "unavailable", "Billing could not be reached, so the account was not deleted.");
        }
        throw error;
      }
      return;
    default: {
      const unreachable: never = ctx.billingProvider.kind;
      throw new Error(`Unhandled billing provider: ${String(unreachable)}`);
    }
  }
}

export function billingFailure(error: unknown): unknown {
  if (error instanceof ApiError) return error;
  if (error instanceof BillingNotConfiguredError) return billingNotConfigured();
  if (error instanceof BillingCustomerMissingError) {
    return new ApiError(404, "not_found", "This account has no billing customer yet.");
  }
  if (error instanceof PaddleApiError) return new ApiError(502, "unavailable", "Billing could not be reached. Try again in a few minutes.");
  return error;
}

export function billingNotConfigured(): ApiError {
  return new ApiError(503, "billing_not_configured", "Billing is not configured.");
}

function addonKey(value: string): AddonKey | undefined {
  switch (value) {
    case "pack_500":
    case "pack_2000":
    case "seat":
      return value;
    default:
      return undefined;
  }
}

function catalogPlan(value: string): CatalogPlan | undefined {
  switch (value) {
    case "creator":
    case "pro":
    case "team":
    case "founding":
      return value;
    default:
      return undefined;
  }
}

function billingInterval(value: string): BillingInterval | undefined {
  switch (value) {
    case "month":
    case "year":
      return value;
    default:
      return undefined;
  }
}

/** The signed-in website account behind a billing write: session cookie and CSRF, never a key or a token. */
export async function webSession(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<AccountRequester> {
  const account = requireAccount(await identify(req, res, ctx, { allowSession: true }));
  if (!account.cookieAuth) throw new ApiError(403, "forbidden", "Sign in on the website to use this endpoint.");
  requireCsrf(req, account);
  return account;
}
