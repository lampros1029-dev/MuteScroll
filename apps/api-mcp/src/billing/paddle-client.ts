import { normalizeEmail } from "../accounts/email.js";
import { DiscountRefusedError, type DiscountRefusal } from "./provider.js";

/**
 * Paddle returned a non-success status, or a success body we could not read.
 * The message never includes the response body.
 * `customerMissing` is set only when a `ctm_` id we sent is the entity Paddle could not find.
 */
export class PaddleApiError extends Error {
  constructor(
    readonly status: number,
    readonly customerMissing = false,
  ) {
    super("Paddle request failed");
    this.name = "PaddleApiError";
  }
}

export interface PaddleTransaction {
  readonly transactionId: string;
  readonly url: string | null;
  readonly customerId: string | null;
  readonly subscriptionId: string | null;
}

/** What a discount needs to know about a transaction. A price id is null when Paddle did not send one. */
export interface PaddleTransactionState {
  readonly status: string | null;
  readonly discountId: string | null;
  readonly priceIds: readonly (string | null)[];
}

/**
 * Thin Paddle Billing REST client. Callers choose the host: sandbox when the key contains `sdbx`.
 * This client does not create products, prices, or customers.
 */
export class PaddleClient {
  constructor(
    private readonly apiKey: string,
    private readonly baseUrl: string,
    private readonly fetchImpl: typeof fetch,
  ) {}

  async createTransaction(input: {
    readonly priceId: string;
    readonly userId: string;
    readonly checkoutNonce: string;
    readonly email?: string;
    /** An existing `ctm_` id. An email or a MuteScroll user id is ignored. */
    readonly customerId?: string;
    /** Additional custom_data fields (merged with user_id and checkout_nonce). */
    readonly customData?: Record<string, unknown>;
    /** A `dsc_` id to open the checkout with. */
    readonly discountId?: string;
  }): Promise<PaddleTransaction> {
    const email = input.email === undefined ? null : normalizeEmail(input.email);
    const customerId = input.customerId !== undefined && isPaddleId(input.customerId, "ctm") ? input.customerId : undefined;
    const customData = {
      user_id: input.userId,
      checkout_nonce: input.checkoutNonce,
      ...(input.customData ?? {}),
    };
    const response = await this.fetchImpl(`${this.baseUrl}/transactions`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${this.apiKey}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        items: [{ price_id: input.priceId, quantity: 1 }],
        custom_data: customData,
        collection_mode: "automatic",
        ...(input.discountId === undefined ? {} : { discount_id: input.discountId }),
        ...(customerId !== undefined ? { customer_id: customerId } : email === null ? {} : { customer: { email } }),
      }),
    });
    if (!response.ok) throw await transactionFailure(response, customerId);
    let payload: unknown;
    try {
      payload = (await response.json()) as unknown;
    } catch {
      throw new PaddleApiError(response.status);
    }
    const data = asRecord(asRecord(payload)?.["data"]);
    const id = data?.["id"];
    if (data === undefined || typeof id !== "string" || id.length === 0) throw new PaddleApiError(response.status);
    const checkoutUrl = asRecord(data["checkout"])?.["url"];
    const returnedCustomerId = data["customer_id"];
    const subscriptionId = data["subscription_id"];
    return {
      transactionId: id,
      url: typeof checkoutUrl === "string" ? checkoutUrl : null,
      customerId: typeof returnedCustomerId === "string" ? returnedCustomerId : null,
      subscriptionId: typeof subscriptionId === "string" ? subscriptionId : null,
    };
  }

  /** Null when this Paddle account has no such transaction. */
  async readTransaction(transactionId: string): Promise<PaddleTransactionState | null> {
    const response = await this.fetchImpl(`${this.baseUrl}/transactions/${encodeURIComponent(transactionId)}`, {
      method: "GET",
      headers: { authorization: `Bearer ${this.apiKey}` },
    });
    if (!response.ok) {
      await response.arrayBuffer().catch(() => undefined);
      if (response.status === 404) return null;
      throw new PaddleApiError(response.status);
    }
    let payload: unknown;
    try {
      payload = (await response.json()) as unknown;
    } catch {
      throw new PaddleApiError(response.status);
    }
    const data = asRecord(asRecord(payload)?.["data"]);
    if (data === undefined) throw new PaddleApiError(response.status);
    const items = Array.isArray(data["items"]) ? data["items"] : [];
    return {
      status: stringOrNull(data["status"]),
      discountId: stringOrNull(data["discount_id"]),
      priceIds: items.map((item) => stringOrNull(asRecord(asRecord(item)?.["price"])?.["id"])),
    };
  }

  /** Paddle recalculates the totals. The items, the customer and custom_data are left as they are. */
  async setTransactionDiscount(transactionId: string, discountId: string): Promise<void> {
    const response = await this.fetchImpl(`${this.baseUrl}/transactions/${encodeURIComponent(transactionId)}`, {
      method: "PATCH",
      headers: {
        authorization: `Bearer ${this.apiKey}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({ discount_id: discountId }),
    });
    if (!response.ok) throw await transactionFailure(response, undefined);
    await response.arrayBuffer().catch(() => undefined);
  }

  async createPortalSession(customerId: string): Promise<string> {
    const response = await this.fetchImpl(`${this.baseUrl}/customers/${encodeURIComponent(customerId)}/portal-sessions`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${this.apiKey}`,
        "content-type": "application/json",
      },
      body: "{}",
    });
    if (!response.ok) {
      await response.arrayBuffer().catch(() => undefined);
      throw new PaddleApiError(response.status);
    }
    let payload: unknown;
    try {
      payload = (await response.json()) as unknown;
    } catch {
      throw new PaddleApiError(response.status);
    }
    const data = asRecord(asRecord(payload)?.["data"]);
    const overview = asRecord(asRecord(data?.["urls"])?.["general"])?.["overview"];
    if (typeof overview !== "string" || !overview.startsWith("https://")) throw new PaddleApiError(response.status);
    return overview;
  }

  /** 409 means Paddle already cancelled it. 404 means that subscription is not on this account. Both are the state we want. */
  async cancelSubscription(subscriptionId: string): Promise<void> {
    const response = await this.fetchImpl(`${this.baseUrl}/subscriptions/${encodeURIComponent(subscriptionId)}/cancel`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${this.apiKey}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({ effective_from: "immediately" }),
    });
    if (response.status === 409 || response.status === 404) {
      await response.arrayBuffer().catch(() => undefined);
      return;
    }
    if (!response.ok) {
      await response.arrayBuffer().catch(() => undefined);
      throw new PaddleApiError(response.status);
    }
    await response.arrayBuffer().catch(() => undefined);
  }

  /** Subscription body, or null when Paddle does not return one. The body is never placed on an error. */
  async readSubscription(subscriptionId: string): Promise<Record<string, unknown> | null> {
    if (!isPaddleId(subscriptionId, "sub")) return null;
    const response = await this.fetchImpl(`${this.baseUrl}/subscriptions/${encodeURIComponent(subscriptionId)}`, {
      method: "GET",
      headers: { authorization: `Bearer ${this.apiKey}` },
    });
    if (!response.ok) {
      await response.arrayBuffer().catch(() => undefined);
      return null;
    }
    let payload: unknown;
    try {
      payload = (await response.json()) as unknown;
    } catch {
      return null;
    }
    const data = asRecord(asRecord(payload)?.["data"]);
    return data ?? null;
  }
}

/**
 * The error for a refused transaction write. Only Paddle's documented code is read from the body, and
 * nothing from the body is kept on the error. `customerMissing` is true only for a 404 whose detail names
 * the customer id this request sent. Other 404s stay ordinary failures.
 */
async function transactionFailure(response: Response, customerId: string | undefined): Promise<DiscountRefusedError | PaddleApiError> {
  let error: Record<string, unknown> | undefined;
  try {
    error = asRecord(asRecord((await response.json()) as unknown)?.["error"]);
  } catch {
    return new PaddleApiError(response.status);
  }
  const code = error?.["code"];
  const refusal = discountRefusal(code);
  if (refusal !== null) return new DiscountRefusedError(refusal);
  const detail = error?.["detail"];
  const customerMissing =
    customerId !== undefined && response.status === 404 && code === "not_found" && typeof detail === "string" && detail.includes(customerId);
  return new PaddleApiError(response.status, customerMissing);
}

/**
 * Paddle error codes that mean the discount cannot go on this transaction
 * (developer.paddle.com/errors/discounts and /errors/transactions). Anything else is an ordinary failure.
 */
function discountRefusal(code: unknown): DiscountRefusal | null {
  switch (code) {
    case "discount_usage_limit_exceeded":
      return "used_up";
    case "discount_expired":
      return "expired";
    case "transaction_discount_not_found":
      return "not_found";
    case "transaction_discount_not_eligible":
      return "not_applicable";
    // Paid or billed since it was read, or a payment is running on it right now.
    case "transaction_immutable":
    case "transaction_immutable_while_processing_payment":
      return "payment_started";
    default:
      return null;
  }
}

function isPaddleId(value: string, prefix: "ctm" | "sub"): boolean {
  return new RegExp(`^${prefix}_[A-Za-z0-9]{1,60}$`).test(value);
}

function stringOrNull(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  return value as Record<string, unknown>;
}
