import { MemoryAuthTokenStore, type AuthTokenStore } from "./accounts/auth-tokens.js";
import { MemoryExternalIdentityStore, type ExternalIdentityStore } from "./accounts/external-identities.js";
import type { ApiKeyStore, SessionStore, UserStore } from "./accounts/types.js";
import { MemoryApiKeyStore, MemorySessionStore, MemoryUserStore } from "./accounts/memory-stores.js";
import { MemoryPromoStore, type PromoStore } from "./accounts/promo-store.js";
import type { Config } from "./config.js";
import { MemoryBillingLinkStore, type BillingLinkStore } from "./billing/billing-links.js";
import { MemoryBillingEventLog, type BillingEventLog } from "./billing/event-log.js";
import type { CreditLedger } from "./billing/credit-ledger.js";
import { MemoryCreditLedger } from "./billing/memory-credit-ledger.js";
import { MemoryJobOutcomeStore, type JobOutcomeStore } from "./jobs/job-outcomes.js";
import type { JobStore } from "./jobs/job-store.js";
import { MemoryJobStore } from "./jobs/memory-job-store.js";
import type { JobTtls } from "./jobs/types.js";
import { createPostgresStores } from "./db/pg-stores.js";
import type { OAuthStore } from "./oauth/types.js";
import { MemoryOAuthStore } from "./oauth/memory-store.js";
import type { UserAttributionStore, ConversionEventStore } from "./attribution/types.js";
import { MemoryUserAttributionStore, MemoryConversionEventStore } from "./attribution/memory-attribution.js";
import { MemoryMcpClientSessionStore, type McpClientSessionStore } from "./mcp/client-session.js";
import { MemoryTeamStore, type TeamStore } from "./teams/team-store.js";

/** Everything the server persists. Either all in memory, or all in Postgres (DATABASE_URL). */
export interface Stores {
  readonly jobs: JobStore;
  /** Per-day counts of how jobs ended. Kept after the jobs themselves expire. */
  readonly jobOutcomes: JobOutcomeStore;
  readonly users: UserStore;
  readonly sessions: SessionStore;
  readonly apiKeys: ApiKeyStore;
  readonly oauth: OAuthStore;
  readonly authTokens: AuthTokenStore;
  readonly ledger: CreditLedger;
  readonly billingEvents: BillingEventLog;
  /** Paddle ids this server created, each tied to the user who started checkout. */
  readonly billingLinks: BillingLinkStore;
  /** Google subjects linked to accounts. */
  readonly identities: ExternalIdentityStore;
  /** UTM attribution tracking. */
  readonly userAttribution: UserAttributionStore;
  /** Conversion events (signup, purchase). */
  readonly conversionEvents: ConversionEventStore;
  /** MCP initialize clientInfo, keyed by session id or bearer hash. */
  readonly mcpSessions: McpClientSessionStore;
  /** Team members and pending invites. */
  readonly teams: TeamStore;
  /** Accounts that redeemed the unlimited promo code. */
  readonly promos: PromoStore;
  /** Applies the migrations that are new to the database and returns their names. Nothing to do for memory stores. */
  migrate(): Promise<string[]>;
  close(): Promise<void>;
}

export interface MemoryStoresOptions {
  readonly ttl: JobTtls;
  readonly now: () => number;
}

export function createMemoryStores(options: MemoryStoresOptions): Stores {
  const users = new MemoryUserStore();
  const ledger = new MemoryCreditLedger(users);
  return {
    jobs: new MemoryJobStore({ ttl: options.ttl, now: options.now }),
    jobOutcomes: new MemoryJobOutcomeStore(),
    users,
    sessions: new MemorySessionStore(),
    apiKeys: new MemoryApiKeyStore(),
    oauth: new MemoryOAuthStore(),
    authTokens: new MemoryAuthTokenStore(),
    ledger,
    ...memoryPurchaseStores(users, () => ledger.firstChargeTimes()),
    billingLinks: new MemoryBillingLinkStore(),
    identities: new MemoryExternalIdentityStore(),
    userAttribution: new MemoryUserAttributionStore(),
    mcpSessions: new MemoryMcpClientSessionStore(),
    teams: new MemoryTeamStore(),
    promos: new MemoryPromoStore(users),
    migrate: async () => [],
    close: async () => undefined,
  };
}

/** The event log stores a purchase together with its event id, so it writes to the conversion store's rows. */
function memoryPurchaseStores(users: MemoryUserStore, firstChargeTimes: () => ReadonlyMap<string, number>): Pick<Stores, "billingEvents" | "conversionEvents"> {
  const conversionEvents = new MemoryConversionEventStore(firstChargeTimes);
  return { conversionEvents, billingEvents: new MemoryBillingEventLog(users, conversionEvents) };
}

export function createStores(config: Config, now: () => number): Stores {
  if (config.databaseUrl === undefined) return createMemoryStores({ ttl: config.jobTtl, now });
  return createPostgresStores({ connectionString: config.databaseUrl, ttl: config.jobTtl, now });
}
