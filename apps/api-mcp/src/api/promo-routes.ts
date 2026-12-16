import type { IncomingMessage, ServerResponse } from "node:http";

import type { RedeemUnlimitedResult } from "../accounts/promo-store.js";
import { hashSecret, safeEqual } from "../accounts/secrets.js";
import { normalizePromoCode, PROMO_CODE_MAX_CHARS } from "../billing/promo-config.js";
import { DiscountRefusedError, type DiscountRefusal } from "../billing/provider.js";
import type { AppContext } from "../context.js";
import { sendJson } from "../http/respond.js";
import { logEvent } from "../log.js";
import { billingFailure, billingNotConfigured, openCheckout, webSession } from "./billing-routes.js";
import { objectBody, readJsonRequest, requiredString } from "./body.js";
import { ApiError } from "./errors.js";
import { rateLimited } from "./failures.js";
import { callerOf, type AccountRequester } from "./identity.js";

/**
 * POST /v1/promo { code, transaction_id? }. Session and CSRF. One code gives the account free unlimited
 * use; the other puts the founding discount on a Pro yearly checkout. The code is never logged.
 */
export async function redeemPromo(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const account = await webSession(req, res, ctx);
  const body = objectBody(await readJsonRequest(req, ctx.config.jsonMaxBodyBytes), ["code", "transaction_id"]);
  const code = requiredString(body, "code", PROMO_CODE_MAX_CHARS);
  const transactionId = body["transaction_id"] === undefined ? undefined : requiredString(body, "transaction_id", 128);
  countAttempt(ctx, account);

  const codeHash = hashSecret(normalizePromoCode(code));
  const { unlimitedCode, founding } = ctx.config.promo;
  // Both are always compared, so the time taken does not say which code was close.
  const isUnlimited = matches(codeHash, unlimitedCode);
  const isFounding = matches(codeHash, founding?.code);
  if (isUnlimited) {
    await redeemUnlimited(ctx, account, codeHash);
    sendJson(res, 200, { kind: "unlimited" });
    return;
  }
  if (!isFounding) throw promoNotFound();
  if (transactionId === undefined) {
    const url = await openFoundingCheckout(ctx, account);
    sendJson(res, 200, { kind: "checkout", url });
    return;
  }
  await applyFoundingDiscount(ctx, account, transactionId);
  sendJson(res, 200, { kind: "discount_applied" });
}

/** Counted per account and per client IP, right codes included. A refused attempt is not counted twice. */
function countAttempt(ctx: AppContext, account: AccountRequester): void {
  const keys = [`user:${account.user.id}`, `ip:${account.clientKey}`];
  for (const key of keys) {
    const limit = ctx.promoLimiter.check(key);
    if (!limit.allowed) throw rateLimited(ctx, callerOf(account), limit.retryAfterMs);
  }
  for (const key of keys) ctx.promoLimiter.hit(key);
}

/** Equal-length digests, so the comparison takes the same time whatever was typed. */
function matches(codeHash: string, configured: string | undefined): boolean {
  return configured !== undefined && safeEqual(codeHash, hashSecret(normalizePromoCode(configured)));
}

async function redeemUnlimited(ctx: AppContext, account: AccountRequester, codeHash: string): Promise<void> {
  const result: RedeemUnlimitedResult = await ctx.stores.promos.redeemUnlimited({
    codeHash,
    userId: account.user.id,
    maxAccounts: ctx.config.promo.unlimitedMaxAccounts,
    now: ctx.now(),
  });
  switch (result) {
    case "granted":
      logEvent("promo.unlimited_granted");
      return;
    case "already":
      return;
    case "full":
    case "withdrawn":
      throw promoUsedUp();
    case "unknown_user":
      throw new ApiError(401, "unauthorized", "Sign in to use a code.");
    default: {
      const neverResult: never = result;
      throw new Error(`Unhandled redemption result: ${String(neverResult)}`);
    }
  }
}

async function openFoundingCheckout(ctx: AppContext, account: AccountRequester): Promise<string> {
  try {
    return await openCheckout(ctx, { userId: account.user.id, email: account.user.email, plan: "founding", interval: "year" });
  } catch (error) {
    throw promoFailure(error);
  }
}

async function applyFoundingDiscount(ctx: AppContext, account: AccountRequester, transactionId: string): Promise<void> {
  if (ctx.billingProvider.kind === "fake") throw billingNotConfigured();
  try {
    await ctx.billingProvider.applyFoundingDiscount({ userId: account.user.id, transactionId });
  } catch (error) {
    throw promoFailure(error);
  }
}

function promoFailure(error: unknown): unknown {
  return error instanceof DiscountRefusedError ? discountRefused(error.reason) : billingFailure(error);
}

function discountRefused(reason: DiscountRefusal): ApiError {
  switch (reason) {
    case "used_up":
      return promoUsedUp();
    case "expired":
    case "not_found":
      return promoNotFound();
    case "not_applicable":
      return new ApiError(409, "promo_not_applicable", "This code is for Pro, billed yearly.");
    case "payment_started":
      return new ApiError(409, "promo_payment_started", "This payment is already being processed or is finished, so a code can't be added to it.");
    default: {
      const neverReason: never = reason;
      return neverReason;
    }
  }
}

function promoNotFound(): ApiError {
  return new ApiError(404, "promo_not_found", "That code isn't valid.");
}

function promoUsedUp(): ApiError {
  return new ApiError(409, "promo_used_up", "This code has reached its limit.");
}
