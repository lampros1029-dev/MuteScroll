import { randomBytes } from "node:crypto";

import { readPaddleId, type BillingLinkStore } from "./billing-links.js";
import { billingIntervalFromRecord, interpretPaddleNotification } from "./paddle-events.js";
import { priceIdForAddon, priceIdForCheckout } from "./paddle-config.js";
import { verifyPaddleSignature } from "./paddle-signature.js";
import { PaddleApiError, PaddleClient, type PaddleTransaction } from "./paddle-client.js";
import {
  BillingCustomerMissingError,
  BillingNotConfiguredError,
  DiscountRefusedError,
  type BillingProvider,
  type AddonCheckoutInput,
  type CheckoutInput,
  type CheckoutSession,
  type PortalSession,
  type WebhookVerification,
} from "./provider.js";
import type { UserAttributionStore } from "../attribution/types.js";

/** Paddle Billing (merchant of record). Checkout opens a transaction; plan changes arrive as webhooks. */
export class PaddleBillingProvider implements BillingProvider {
  readonly kind = "paddle" as const;

  constructor(
    private readonly client: PaddleClient,
    private readonly webhookSecret: string | undefined,
    private readonly prices: Readonly<Record<string, string>>,
    private readonly links: BillingLinkStore,
    private readonly attribution: UserAttributionStore,
    /** Discount that takes Pro yearly to the Founding Pass price. Unset: founding has its own price id. */
    private readonly foundingDiscountId: string | undefined,
  ) {}

  async createCheckout(input: CheckoutInput): Promise<CheckoutSession> {
    if (input.plan === "founding" && this.foundingDiscountId !== undefined) {
      // The button and the typed code use the same discount, so they share Paddle's one usage limit.
      return this.openTransaction(input.userId, input.email, this.proYearlyPriceId(), this.foundingDiscountId);
    }
    const priceId = priceIdForCheckout(this.prices, input.plan, input.interval);
    if (priceId === undefined) throw new BillingNotConfiguredError();
    return this.openTransaction(input.userId, input.email, priceId);
  }

  async applyFoundingDiscount(input: { readonly userId: string; readonly transactionId: string }): Promise<void> {
    if (this.foundingDiscountId === undefined) throw new BillingNotConfiguredError();
    const priceId = this.proYearlyPriceId();
    const transactionId = readPaddleId(input.transactionId, "txn");
    // Paddle is only asked about a checkout this server opened for this account.
    if (transactionId === null || (await this.links.userFor(transactionId)) !== input.userId) throw new DiscountRefusedError("not_applicable");
    const transaction = await this.client.readTransaction(transactionId);
    if (transaction === null || transaction.status === "canceled") throw new DiscountRefusedError("not_applicable");
    // Before the price check: a finished payment for another plan must not be answered with a second one.
    if (transaction.status !== "draft" && transaction.status !== "ready") throw new DiscountRefusedError("payment_started");
    if (transaction.priceIds.length !== 1 || transaction.priceIds[0] !== priceId) throw new DiscountRefusedError("not_applicable");
    if (transaction.discountId === this.foundingDiscountId) return;
    await this.client.setTransactionDiscount(transactionId, this.foundingDiscountId);
  }

  async createAddonCheckout(input: AddonCheckoutInput): Promise<CheckoutSession> {
    const priceId = priceIdForAddon(this.prices, input.addon);
    if (priceId === undefined) throw new BillingNotConfiguredError();
    return this.openTransaction(input.userId, input.email, priceId);
  }

  async createPortalSession(userId: string): Promise<PortalSession> {
    const customerId = (await this.links.idsForUser(userId)).find((id) => id.startsWith("ctm_"));
    if (customerId === undefined) throw new BillingCustomerMissingError();
    return { url: await this.client.createPortalSession(customerId) };
  }

  async subscriptionInterval(userId: string): Promise<"month" | "year" | null> {
    const ids = await this.links.idsForUser(userId);
    for (const id of ids) {
      if (readPaddleId(id, "sub") !== id) continue;
      const data = await this.client.readSubscription(id);
      if (data === null) continue;
      const interval = billingIntervalFromRecord(data, this.prices);
      if (interval !== null) return interval;
    }
    return null;
  }

  async cancelSubscriptions(userId: string): Promise<void> {
    const subscriptionIds = (await this.links.idsForUser(userId)).filter((id) => id.startsWith("sub_"));
    for (const subscriptionId of subscriptionIds) {
      await this.client.cancelSubscription(subscriptionId);
    }
  }

  verifyWebhook(rawBody: Uint8Array, signatureHeader: string | undefined, now: number): WebhookVerification {
    if (this.webhookSecret === undefined || this.webhookSecret.trim() === "") return { ok: false, reason: "missing_signature" };
    const signature = verifyPaddleSignature(rawBody, signatureHeader, this.webhookSecret, now);
    if (!signature.ok) return signature;
    const interpreted = interpretPaddleNotification(Buffer.from(rawBody).toString("utf8"), this.prices, now);
    if (!interpreted.ok) return { ok: false, reason: "malformed" };
    return {
      ok: true,
      eventId: interpreted.eventId,
      eventType: interpreted.eventType,
      occurredAt: interpreted.occurredAt,
      change: interpreted.change,
      subject: interpreted.subject,
      claimedUserId: interpreted.claimedUserId,
    };
  }

  /**
   * Opens one automatic Paddle checkout. A stored `ctm_` is reused; an email is never sent as that id.
   * A customer id this Paddle account does not have is dropped, and checkout continues with the account email.
   */
  private async createTransaction(
    userId: string,
    email: string,
    priceId: string,
    checkoutNonce: string,
    customerId: string | undefined,
    discountId: string | undefined,
  ): Promise<PaddleTransaction> {
    const userAttribution = await this.attribution.get(userId);
    const customData: Record<string, unknown> = {};

    if (userAttribution !== undefined) {
      const attribution = userAttribution.lastTouch.utmCampaign !== null ? userAttribution.lastTouch : userAttribution.firstTouch;
      if (attribution.utmSource !== null) customData.utm_source = attribution.utmSource;
      if (attribution.utmMedium !== null) customData.utm_medium = attribution.utmMedium;
      if (attribution.utmCampaign !== null) customData.utm_campaign = attribution.utmCampaign;
      if (attribution.utmContent !== null) customData.utm_content = attribution.utmContent;
      if (attribution.utmTerm !== null) customData.utm_term = attribution.utmTerm;
      if (attribution.referrerHost !== null) customData.referrer_host = attribution.referrerHost;
      if (attribution.landingPath !== null) customData.landing_path = attribution.landingPath;
    }

    try {
      return await this.client.createTransaction({ priceId, userId, checkoutNonce, email, customerId, customData, discountId });
    } catch (error) {
      if (!(error instanceof PaddleApiError) || !error.customerMissing || customerId === undefined) throw error;
      await this.links.forget(customerId);
      return this.client.createTransaction({ priceId, userId, checkoutNonce, email, customData, discountId });
    }
  }

  /** Opens one automatic Paddle checkout. A stored `ctm_` is reused; an email is never sent as that id. */
  private async openTransaction(userId: string, email: string, priceId: string, discountId?: string): Promise<CheckoutSession> {
    const checkoutNonce = randomBytes(18).toString("base64url");
    if (!(await this.links.bind(checkoutNonce, userId))) throw new Error("Could not record the checkout");
    const customerId = await this.linkedCustomerId(userId);
    const created = await this.createTransaction(userId, email, priceId, checkoutNonce, customerId, discountId);
    const transactionId = readPaddleId(created.transactionId, "txn");
    if (transactionId === null) throw new PaddleApiError(200);
    if (!(await this.links.bind(transactionId, userId))) throw new Error("Could not record the checkout");
    const createdCustomerId = readPaddleId(created.customerId, "ctm");
    const subscriptionId = readPaddleId(created.subscriptionId, "sub");
    if (createdCustomerId !== null && !(await this.links.bind(createdCustomerId, userId))) throw new Error("Could not record the checkout");
    if (subscriptionId !== null && !(await this.links.bind(subscriptionId, userId))) throw new Error("Could not record the checkout");
    return { transactionId, url: created.url };
  }

  /** Only the explicit yearly key: a bare `pro` price could be the monthly one, which the discount is not for. */
  private proYearlyPriceId(): string {
    const priceId = this.prices["pro_year"];
    if (priceId === undefined) throw new BillingNotConfiguredError();
    return priceId;
  }

  private async linkedCustomerId(userId: string): Promise<string | undefined> {
    const ids = await this.links.idsForUser(userId);
    for (const id of ids) {
      if (readPaddleId(id, "ctm") === id) return id;
    }
    return undefined;
  }
}
