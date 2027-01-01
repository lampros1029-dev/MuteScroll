import { creditsForDuration } from "@mutescroll/shared";

import type { Caller } from "./caller.js";
import type { Config } from "./config.js";
import { applyDueDowngrades } from "./billing/apply-subscription.js";
import { Billing } from "./billing/billing.js";
import { createBillingProvider } from "./billing/create-provider.js";
import type { BillingProvider } from "./billing/provider.js";
import { recordJobOutcome } from "./jobs/job-outcomes.js";
import { FailedCallCounter } from "./mcp/failed-call-counter.js";
import { JobRunner } from "./jobs/job-runner.js";
import type { JobStore } from "./jobs/job-store.js";
import { TranscriptionService } from "./jobs/transcription-service.js";
import { CreditQuota } from "./quota/credit-quota.js";
import { billableSeconds } from "./quota/run-limit.js";
import { SlidingWindowLimiter } from "./quota/sliding-window.js";
import { createGoogleAuthClient, type GoogleAuthClient } from "./accounts/google-oauth.js";
import { createMailer, type Mailer } from "./mail/gmail.js";
import { RelayCoordinator } from "./relay/coordinator.js";
import { createStores, type Stores } from "./stores.js";
import { accountCallerFor } from "./teams/access.js";
import { UploadTokenStore } from "./upload/tokens.js";
import { buildWorkerEnv, SubprocessMediaWorker } from "./worker/subprocess-worker.js";
import type { MediaWorker } from "./worker/types.js";

/** Everything the HTTP routes and MCP tools need. Built once per process. */
export interface AppContext {
  readonly config: Config;
  readonly stores: Stores;
  readonly store: JobStore;
  readonly service: TranscriptionService;
  readonly quota: CreditQuota;
  readonly billing: Billing;
  readonly billingProvider: BillingProvider;
  /** Transcribe calls per anonymous client per minute. */
  readonly rateLimiter: SlidingWindowLimiter;
  /** Transcribe calls per account per minute. */
  readonly accountRateLimiter: SlidingWindowLimiter;
  readonly signupLimiter: SlidingWindowLimiter;
  readonly loginLimiter: SlidingWindowLimiter;
  /** Failed password logins per email address, from any IP. Only failures count. */
  readonly failedLoginLimiter: SlidingWindowLimiter;
  readonly mailLimiter: SlidingWindowLimiter;
  /** Promo codes tried, per account and per client IP. Keeps the codes from being guessed. */
  readonly promoLimiter: SlidingWindowLimiter;
  readonly mailer: Mailer;
  /** Google account sign-in. Tests inject a fake that never calls Google. */
  readonly google: GoogleAuthClient;
  readonly uploads: UploadTokenStore;
  /** The home relay for links the host refused this server (bot check, or HTTP 429). Inert when RELAY_TOKEN is unset. */
  readonly relay: RelayCoordinator;
  /** MCP calls that were answered with a failure, by reason. */
  readonly failedCalls: FailedCallCounter;
  readonly now: () => number;
  close(): Promise<void>;
}

export interface ContextOverrides {
  /** Defaults to the subprocess worker. Tests inject a fake. */
  readonly worker?: MediaWorker;
  readonly now?: () => number;
  /** Defaults to stores chosen by DATABASE_URL. Tests inject memory or throwaway-schema Postgres stores. */
  readonly stores?: Stores;
  /** Defaults to Paddle when PADDLE_API_KEY is set, otherwise the in-memory fake. */
  readonly billingProvider?: BillingProvider;
  /** Defaults to Gmail when all three GMAIL_OAUTH_* names are set. */
  readonly mailer?: Mailer;
  /** Defaults to the Google client built from GOOGLE_OAUTH_CLIENT_ID and GOOGLE_OAUTH_CLIENT_SECRET. */
  readonly google?: GoogleAuthClient;
}

const RATE_WINDOW_MS = 60_000;
const HOUR_MS = 60 * 60 * 1000;
const PROMO_WINDOW_MS = 15 * 60 * 1000;

export function createContext(config: Config, overrides: ContextOverrides = {}): AppContext {
  const now = overrides.now ?? Date.now;
  const worker =
    overrides.worker ??
    new SubprocessMediaWorker({
      python: config.worker.python,
      cwd: config.worker.cwd,
      timeoutMs: config.worker.timeoutMs,
      env: buildWorkerEnv(process.env),
    });

  const stores = overrides.stores ?? createStores(config, now);
  const quota = new CreditQuota({ allowance: config.anonCredits, windowMs: config.anonQuotaWindowMs, now });
  const billing = new Billing({ quota, ledger: stores.ledger, now });
  const billingProvider = overrides.billingProvider ?? createBillingProvider(config, fetch, stores.billingLinks, stores.userAttribution);
  const uploads = new UploadTokenStore({ ttlMs: config.uploadTokenTtlMs, now });
  const runner: JobRunner = new JobRunner({
    store: stores.jobs,
    worker,
    concurrency: config.jobConcurrency,
    creditsFor: (transcript, maxSeconds) => creditsForDuration(billableSeconds(transcript, maxSeconds)),
    recordOutcome: (job, outcome) => recordJobOutcome(stores, job, outcome, now()),
    ...(config.relay.token === undefined ? {} : { handoff: (job, source, code, reason): boolean => relay.offer(job, source, code, reason) }),
  });
  const relay: RelayCoordinator = new RelayCoordinator({ config: config.relay, runner, now });
  const service = new TranscriptionService({
    store: stores.jobs,
    runner,
    billing,
    users: stores.users,
    uploads,
    now,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    mediaMaxSeconds: config.mediaMaxSeconds,
    callerFor: (user) => accountCallerFor(stores, user),
  });
  const failedCalls = new FailedCallCounter(stores.jobOutcomes, now);
  return {
    config,
    stores,
    store: stores.jobs,
    service,
    quota,
    billing,
    billingProvider,
    rateLimiter: new SlidingWindowLimiter({ limit: config.anonRequestsPerMinute, windowMs: RATE_WINDOW_MS, now }),
    accountRateLimiter: new SlidingWindowLimiter({ limit: config.accountRequestsPerMinute, windowMs: RATE_WINDOW_MS, now }),
    signupLimiter: new SlidingWindowLimiter({ limit: config.signupsPerIpPerHour, windowMs: HOUR_MS, now }),
    loginLimiter: new SlidingWindowLimiter({ limit: config.loginsPerIpPerMinute, windowMs: RATE_WINDOW_MS, now }),
    failedLoginLimiter: new SlidingWindowLimiter({ limit: config.failedLoginsPerAccountPerHour, windowMs: HOUR_MS, now }),
    mailLimiter: new SlidingWindowLimiter({ limit: config.authMailPerIpPerHour, windowMs: HOUR_MS, now }),
    promoLimiter: new SlidingWindowLimiter({ limit: config.promo.attemptsPerWindow, windowMs: PROMO_WINDOW_MS, now }),
    mailer: overrides.mailer ?? createMailer(config, fetch),
    google: overrides.google ?? createGoogleAuthClient(config.google, fetch),
    uploads,
    relay,
    failedCalls,
    now,
    close: async () => {
      relay.close();
      await failedCalls.flush();
      await stores.close();
    },
  };
}

/** The transcribe-call limiter for this caller: accounts and anonymous clients are counted separately. */
export function transcribeLimiterFor(ctx: AppContext, caller: Caller): SlidingWindowLimiter {
  return caller.kind === "account" ? ctx.accountRateLimiter : ctx.rateLimiter;
}

/** Periodic cleanup of expired jobs, sessions, tokens, quota ledgers and rate-limit buckets. */
export async function runMaintenance(ctx: AppContext): Promise<void> {
  await ctx.service.pruneExpired();
  await ctx.stores.sessions.removeExpired(ctx.now());
  await ctx.stores.oauth.pruneExpired(ctx.now());
  await ctx.stores.mcpSessions.pruneExpired(ctx.now());
  await ctx.stores.teams.pruneExpired(ctx.now());
  // A run that never settled (the process died mid-job) would hold its credit for the rest of the month.
  // Live runs settle well inside the active-job TTL, so holds older than that are released. A late
  // settle still charges correctly, because it shares the release row.
  await ctx.stores.ledger.releaseStaleHolds(ctx.now() - ctx.config.jobTtl.activeMs, ctx.now());
  await applyDueDowngrades(ctx.stores.users, ctx.stores.billingEvents, ctx.now());
  // A relay handoff past its deadline falls back to the server's own failure, in case its timer did not fire.
  await ctx.relay.sweep();
  ctx.uploads.prune();
  ctx.quota.prune();
  ctx.rateLimiter.prune();
  ctx.accountRateLimiter.prune();
  ctx.signupLimiter.prune();
  ctx.loginLimiter.prune();
  ctx.failedLoginLimiter.prune();
  ctx.mailLimiter.prune();
  ctx.promoLimiter.prune();
}
