import type { Config } from "../config.js";
import { MemoryBillingLinkStore, type BillingLinkStore } from "./billing-links.js";
import { FakeBillingProvider } from "./fake-provider.js";
import { PaddleClient } from "./paddle-client.js";
import { PaddleBillingProvider } from "./paddle-provider.js";
import type { BillingProvider } from "./provider.js";
import type { UserAttributionStore } from "../attribution/types.js";
import { MemoryUserAttributionStore } from "../attribution/memory-attribution.js";

/** Paddle when an API key is set; otherwise the in-memory fake. The key is never logged. */
export function createBillingProvider(
  config: Config,
  fetchImpl: typeof fetch = fetch,
  links: BillingLinkStore = new MemoryBillingLinkStore(),
  attribution: UserAttributionStore = new MemoryUserAttributionStore(),
): BillingProvider {
  const { apiKey, apiBaseUrl, webhookSecret, prices } = config.paddle;
  if (apiKey === undefined || apiBaseUrl === undefined) return new FakeBillingProvider();
  const client = new PaddleClient(apiKey, apiBaseUrl, fetchImpl);
  return new PaddleBillingProvider(client, webhookSecret, prices, links, attribution, config.promo.founding?.discountId);
}
