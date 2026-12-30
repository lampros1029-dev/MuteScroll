import type { IncomingMessage, ServerResponse } from "node:http";

import { parseAttributionFromCustomData } from "../attribution/sanitize.js";
import { purchaseConversion } from "../attribution/service.js";
import type { Purchase } from "../attribution/types.js";
import { applySubscriptionChange } from "../billing/apply-subscription.js";
import { authorizeBillingSubject } from "../billing/billing-links.js";
import { parsePaddlePurchase } from "../billing/paddle-money.js";
import type { WebhookFailure, WebhookVerification } from "../billing/provider.js";
import type { AppContext } from "../context.js";
import { BodyError, readRawBody } from "../http/body.js";
import { headerString } from "../http/headers.js";
import { sendJson } from "../http/respond.js";
import { logEvent } from "../log.js";
import { ApiError } from "./errors.js";

const WEBHOOK_MAX_BYTES = 1024 * 1024;

/**
 * POST /v1/paddle/webhook. Paddle calls this directly. It is not a browser request:
 * no session, no API key, and no CSRF cookie. The Paddle-Signature header is the authenticator.
 */
export async function paddleWebhook(req: IncomingMessage, res: ServerResponse, ctx: AppContext): Promise<void> {
  const raw = await readWebhookBody(req);
  const verified = ctx.billingProvider.verifyWebhook(raw, headerString(req.headers["paddle-signature"]), ctx.now());
  if (!verified.ok) throw webhookError(verified.reason);

  const { billingEvents, billingLinks, users } = ctx.stores;
  const purchase = await completedPurchase(ctx, verified, raw);
  if (verified.change === null) {
    const owner = verified.subject === null ? undefined : await authorizeBillingSubject(billingLinks, verified.subject, verified.claimedUserId);
    const recorded = purchase !== null && owner === purchase.userId && (await billingEvents.claim(verified.eventId, ctx.now(), purchase));
    if (!recorded) logEvent("billing.webhook_ignored", { eventType: verified.eventType });
  } else {
    const result = await applySubscriptionChange(users, billingEvents, billingLinks, verified.eventId, verified.change, ctx.now(), {
      occurredAt: verified.occurredAt,
      purchase,
    });
    if (result === "ignored") logEvent("billing.webhook_unlinked", { eventType: verified.eventType });
    if (result === "outdated") logEvent("billing.webhook_outdated", { eventType: verified.eventType });
  }
  sendJson(res, 200, { ok: true });
}

/** The statistics row for a completed transaction. Null for any other event. Whoever stores it checks the owner first. */
async function completedPurchase(ctx: AppContext, verified: Extract<WebhookVerification, { ok: true }>, raw: Uint8Array): Promise<Purchase | null> {
  if (verified.eventType !== "transaction.completed" || verified.claimedUserId === null) return null;
  const money = parsePaddlePurchase(raw);
  const attribution = parseAttributionFromCustomData(money.customData);
  return purchaseConversion(ctx.stores.userAttribution, verified.claimedUserId, attribution, money.amountCents, money.currency);
}

async function readWebhookBody(req: IncomingMessage): Promise<Buffer> {
  try {
    return await readRawBody(req, WEBHOOK_MAX_BYTES);
  } catch (error) {
    if (!(error instanceof BodyError)) throw error;
    switch (error.reason) {
      case "too_large":
        throw new ApiError(413, "too_large", "The request body is too large.");
      case "invalid_json":
        throw new ApiError(400, "invalid_request", "The request body must be valid JSON.");
      default: {
        const neverReason: never = error.reason;
        throw neverReason;
      }
    }
  }
}

function webhookError(reason: WebhookFailure): ApiError {
  switch (reason) {
    case "malformed":
      return new ApiError(400, "invalid_request", "The webhook body is not a Paddle event.");
    case "missing_signature":
    case "bad_signature":
    case "stale_timestamp":
      return new ApiError(401, "unauthorized", "The webhook signature is not valid.");
    default: {
      const neverReason: never = reason;
      return neverReason;
    }
  }
}
