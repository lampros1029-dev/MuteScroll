import { createHash, createHmac, randomBytes } from "node:crypto";

import { afterEach, describe, expect, it, vi } from "vitest";

import { UNLIMITED_ALLOWANCE_CREDITS } from "../../src/billing/billing.js";
import { periodKey, unlimitedPeriodKey } from "../../src/billing/period.js";
import { planDefinition } from "../../src/billing/plans.js";
import type { PlanId } from "../../src/billing/plans.js";
import { FakePaddle } from "../helpers/fake-paddle.js";
import { FakeWorker } from "../helpers/fake-worker.js";
import { sampleUrl } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, bearer, createKey, sessionHeaders, signUp, type AccountSession, type ApiResult } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

// Invented for these tests. The real unlimited code is a secret and lives only in the environment.
const UNLIMITED = "Plum/Kite+77";
const FOUNDING = "MUTESCROLL100";
const DISCOUNT = "dsc_founding1";
const WEBHOOK_SECRET = "whsec_promo_test";
const PRICES = "pro_month=pri_promonth,pro_year=pri_proyear,creator_year=pri_creatoryear,founding=pri_found";

const UNLIMITED_ENV = { PROMO_UNLIMITED_CODE: UNLIMITED };
const PADDLE_ENV = { PADDLE_API_KEY: "test_sdbx_key", PADDLE_PRICE_IDS: PRICES, PADDLE_WEBHOOK_SECRET: WEBHOOK_SECRET };
const FOUNDING_ENV = { ...PADDLE_ENV, PROMO_FOUNDING_CODE: FOUNDING, PROMO_FOUNDING_DISCOUNT_ID: DISCOUNT };

const NOT_FOUND = { error: { code: "promo_not_found", message: "That code isn't valid." } };
const USED_UP = { error: { code: "promo_used_up", message: "This code has reached its limit." } };
const PAYMENT_STARTED = {
  error: { code: "promo_payment_started", message: "This payment is already being processed or is finished, so a code can't be added to it." },
};
const NOT_APPLICABLE = { error: { code: "promo_not_applicable", message: "This code is for Pro, billed yearly." } };

async function userOf(server: RunningServer, account: AccountSession) {
  const user = await server.ctx.stores.users.findByEmail(account.email);
  if (user === undefined) throw new Error("account missing");
  return user;
}

function promo(server: RunningServer, account: AccountSession, code: string, transactionId?: string): Promise<ApiResult> {
  const json = transactionId === undefined ? { code } : { code, transaction_id: transactionId };
  return api(server, "/v1/promo", { method: "POST", headers: sessionHeaders(account), json });
}

function checkout(server: RunningServer, account: AccountSession, plan: string, interval = "year"): Promise<ApiResult> {
  return api(server, "/v1/checkout", { method: "POST", headers: sessionHeaders(account), json: { plan, interval } });
}

function me(server: RunningServer, account: AccountSession): Promise<ApiResult> {
  return api(server, "/v1/me", { headers: { cookie: account.cookie } });
}

function transcribe(server: RunningServer, account: AccountSession, id: string): Promise<ApiResult> {
  return api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl(id) } });
}

/** Spends the account's whole monthly allowance, so an ordinary account is refused next. */
async function spendMonthly(server: RunningServer, userId: string, plan: PlanId): Promise<number> {
  const credits = planDefinition(plan).monthlyCredits;
  const now = server.ctx.now();
  await server.ctx.stores.ledger.reserve({ userId, jobId: "spent", runKey: `spent_${userId}`, period: periodKey(now), credits, allowance: credits, now });
  return credits;
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe.each(STORE_MODES)("POST /v1/promo, unlimited code, on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("turns the account unlimited, changes neither its plan nor the operator flag, and is a no-op the second time", async () => {
    const server = await start(UNLIMITED_ENV);
    const account = await signUp(server);
    expect((await me(server, account)).body.unlimited).toBe(false);

    const first = await promo(server, account, UNLIMITED);
    expect(first.status).toBe(200);
    expect(first.body).toEqual({ kind: "unlimited" });
    const after = await userOf(server, account);
    expect(after).toMatchObject({ promoUnlimited: true, isOperator: false, plan: "free", billingInterval: null, extraSeats: 0, bonusCredits: 0 });

    expect((await promo(server, account, UNLIMITED)).body).toEqual({ kind: "unlimited" });
    const seen = await me(server, account);
    expect(seen.body).toMatchObject({ plan: "free", unlimited: true, seats: { included: 1, extra: 0 } });
    expect(seen.body.credits.remaining).toBe(UNLIMITED_ALLOWANCE_CREDITS);
  });

  it.each([`  ${UNLIMITED}  `, UNLIMITED.toUpperCase(), UNLIMITED.toLowerCase()])("accepts %j: space and case do not matter", async (typed) => {
    const server = await start(UNLIMITED_ENV);
    expect((await promo(server, await signUp(server), typed)).status).toBe(200);
  });

  it("answers the same for a wrong code, a near miss and a feature that is off", async () => {
    const on = await start(UNLIMITED_ENV);
    const account = await signUp(on);
    for (const code of ["nope", "Plum/Kite+7", "Plum/Kite+777", "Plum&#47;Kite+77", "PlumKite77", " "]) {
      const refused = await promo(on, account, code);
      expect(refused.status).toBe(404);
      expect(refused.body).toEqual(NOT_FOUND);
    }
    const off = await start();
    for (const code of [UNLIMITED, FOUNDING]) {
      const refused = await promo(off, await signUp(off), code);
      expect(refused.status).toBe(404);
      expect(refused.body).toEqual(NOT_FOUND);
    }
    expect((await userOf(on, account)).promoUnlimited).toBe(false);
  });

  it("needs a website session with CSRF: anonymous callers, missing tokens and API keys are refused", async () => {
    const server = await start(UNLIMITED_ENV);
    const json = { code: UNLIMITED };
    expect((await api(server, "/v1/promo", { method: "POST", json })).status).toBe(401);
    const account = await signUp(server);
    const noCsrf = await api(server, "/v1/promo", { method: "POST", headers: { cookie: account.cookie }, json });
    expect(noCsrf.status).toBe(403);
    expect(noCsrf.body.error.code).toBe("csrf_failed");
    const key = await createKey(server, account);
    expect((await api(server, "/v1/promo", { method: "POST", headers: bearer(key.key), json })).status).toBe(403);
    expect((await api(server, "/v1/promo", { headers: sessionHeaders(account) })).status).toBe(405);
    expect((await userOf(server, account)).promoUnlimited).toBe(false);
  });

  it.each([{}, { code: "" }, { code: 5 }, { code: "x".repeat(65) }, { code: UNLIMITED, transaction_id: 7 }, { code: UNLIMITED, user_id: "usr_x" }])(
    "refuses the body %j",
    async (json) => {
      const server = await start(UNLIMITED_ENV);
      const account = await signUp(server);
      const refused = await api(server, "/v1/promo", { method: "POST", headers: sessionHeaders(account), json });
      expect(refused.status).toBe(400);
      expect((await userOf(server, account)).promoUnlimited).toBe(false);
    },
  );

  it("stops at the account cap, keeps answering yes to accounts already in, and reopens a place when one is deleted", async () => {
    const server = await start({ ...UNLIMITED_ENV, PROMO_UNLIMITED_MAX_ACCOUNTS: "2" });
    const [a, b, c] = [await signUp(server), await signUp(server), await signUp(server)];
    expect((await promo(server, a, UNLIMITED)).status).toBe(200);
    expect((await promo(server, b, UNLIMITED)).status).toBe(200);
    const full = await promo(server, c, UNLIMITED);
    expect(full.status).toBe(409);
    expect(full.body).toEqual(USED_UP);
    expect((await userOf(server, c)).promoUnlimited).toBe(false);
    expect((await promo(server, a, UNLIMITED)).status).toBe(200);

    expect((await api(server, "/v1/me", { method: "DELETE", headers: sessionHeaders(b) })).status).toBe(204);
    expect((await promo(server, c, UNLIMITED)).status).toBe(200);
  });

  it("limits attempts per account, with Retry-After, and the right code does not get through either", async () => {
    const server = await start({ ...UNLIMITED_ENV, TRUST_PROXY: "true" });
    const account = await signUp(server);
    const from = (ip: string, code: string) =>
      api(server, "/v1/promo", { method: "POST", headers: { ...sessionHeaders(account), "x-forwarded-for": ip }, json: { code } });
    // A different address each time: only the account's own count can refuse.
    for (let i = 0; i < 10; i += 1) expect((await from(`198.51.100.${i}`, `guess-${i}`)).status).toBe(404);
    const limited = await from("198.51.100.99", UNLIMITED);
    expect(limited.status).toBe(429);
    expect(limited.body.error.code).toBe("rate_limited");
    const retry = Number(limited.headers.get("retry-after"));
    expect(retry).toBeGreaterThan(0);
    expect(retry).toBeLessThanOrEqual(15 * 60);
    expect((await userOf(server, account)).promoUnlimited).toBe(false);
  });

  it("limits attempts per client IP across accounts", async () => {
    const server = await start({ ...UNLIMITED_ENV, PROMO_ATTEMPTS_PER_15_MINUTES: "2" });
    const [a, b] = [await signUp(server), await signUp(server)];
    expect((await promo(server, a, "guess-1")).status).toBe(404);
    expect((await promo(server, b, "guess-2")).status).toBe(404);
    expect((await promo(server, await signUp(server), UNLIMITED)).status).toBe(429);
  });

  it("never writes a typed or configured code to the log", async () => {
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    const server = await start(UNLIMITED_ENV);
    const account = await signUp(server);
    await promo(server, account, "wrong-guess-42");
    await promo(server, account, UNLIMITED);
    const written = log.mock.calls.flat().join("\n").toLowerCase();
    expect(written).toContain("promo.unlimited_granted");
    expect(written).not.toContain(UNLIMITED.toLowerCase());
    expect(written).not.toContain("wrong-guess-42");
  });

  it("is never refused for credits, records the usage, keeps pack credits, and gets Pro's length and exports", async () => {
    const worker = new FakeWorker();
    const server = await start(UNLIMITED_ENV, worker);
    const account = await signUp(server);
    const user = await userOf(server, account);
    const spent = await spendMonthly(server, user.id, "free");
    expect((await transcribe(server, account, "promo000001")).status).toBe(402);

    await promo(server, account, UNLIMITED);
    await server.ctx.stores.users.addBonusCredits(user.id, 500);
    const made = await transcribe(server, account, "promo000001");
    expect(made.status).toBe(200);
    expect((await transcribe(server, account, "promo000002")).status).toBe(200);
    expect(worker.requests.map((request) => request.maxSeconds)).toEqual([10_800, 10_800]);
    await vi.waitFor(async () => expect(await server.ctx.stores.ledger.used(user.id, unlimitedPeriodKey(server.ctx.now()))).toBe(2));
    expect(await server.ctx.stores.ledger.used(user.id, periodKey(server.ctx.now()))).toBe(spent);
    expect((await me(server, account)).body.credits.used).toBe(spent + 2);
    expect((await userOf(server, account)).bonusCredits).toBe(500);

    const exported = await api(server, `/v1/transcriptions/${made.body.job_id as string}/export?format=srt`, { headers: { cookie: account.cookie } });
    expect(exported.status).toBe(200);
  });

  it("keeps the file length at Pro's three hours, and under a lower server cap", async () => {
    for (const [cap, expected] of [["18000", 10_800], ["3600", 3600]] as const) {
      const worker = new FakeWorker();
      const server = await start({ ...UNLIMITED_ENV, MEDIA_MAX_SECONDS: cap }, worker);
      const account = await signUp(server);
      await promo(server, account, UNLIMITED);
      await transcribe(server, account, "promolength");
      expect(worker.requests[0]?.maxSeconds).toBe(expected);
    }
  });

  it("gives no API key, extra seat or team", async () => {
    const server = await start(UNLIMITED_ENV);
    const account = await signUp(server);
    await promo(server, account, UNLIMITED);
    const key = await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(account) });
    expect(key.status).toBe(403);
    expect(key.body.error.code).toBe("plan_required");
    expect((await api(server, "/v1/team/invites", { method: "POST", headers: sessionHeaders(account), json: { email: "x@example.test" } })).status).toBe(403);
    const seat = await api(server, "/v1/checkout", { method: "POST", headers: sessionHeaders(account), json: { addon: "seat" } });
    expect(seat.status).toBe(403);
  });

  it("is never charged to a team owner's pool, and keeps the Team limits while in a team", async () => {
    const server = await start(UNLIMITED_ENV);
    const [owner, member] = [await signUp(server), await signUp(server)];
    const ownerId = (await userOf(server, owner)).id;
    const memberId = (await userOf(server, member)).id;
    await server.ctx.stores.users.setPlan(ownerId, "team");
    const now = server.ctx.now();
    const tokenHash = createHash("sha256").update("team-token").digest("hex");
    await server.ctx.stores.teams.saveInvite({ id: "tinv_1", tokenHash, ownerUserId: ownerId, email: member.email, createdAt: now, expiresAt: now + 60_000 });
    expect(await server.ctx.stores.teams.acceptInvite({ id: "tm_1", tokenHash, memberUserId: memberId, maxMembers: 2, now })).toBe("joined");

    await promo(server, member, UNLIMITED);
    expect((await transcribe(server, member, "promoteam01")).status).toBe(200);
    await vi.waitFor(async () => expect(await server.ctx.stores.ledger.used(memberId, unlimitedPeriodKey(now))).toBe(1));
    expect(await server.ctx.stores.ledger.used(ownerId, periodKey(now))).toBe(0);
    // The code is the member's alone: the owner is an ordinary Team account.
    expect((await me(server, owner)).body).toMatchObject({ unlimited: false, credits: { allowance: planDefinition("team").monthlyCredits } });
  });

  it("applies to the same account over MCP with an OAuth connection", async () => {
    const server = await start(UNLIMITED_ENV);
    const account = await signUp(server);
    await spendMonthly(server, (await userOf(server, account)).id, "free");
    const token = await oauthToken(server, account);
    expect((await callTranscribe(server, token, "promomcp001")).error.code).toBe("quota_exceeded");
    await promo(server, account, UNLIMITED);
    const done = await callTranscribe(server, token, "promomcp001");
    expect(done.status).toBe("completed");
    expect(done.quota.remaining_this_period).toBeGreaterThan(900_000);
  });
});

describe.each(STORE_MODES)("POST /v1/promo, founding code, on $name stores", (mode) => {
  const start = serverStarter(mode);

  async function open(env: Record<string, string> = FOUNDING_ENV) {
    const paddle = new FakePaddle().install();
    const server = await start(env);
    const account = await signUp(server);
    return { paddle, server, account };
  }

  it("opens a Pro yearly checkout with the discount when no checkout is open", async () => {
    const { paddle, server, account } = await open();
    const made = await promo(server, account, " mutescroll100 ");
    expect(made.status).toBe(200);
    expect(made.body).toEqual({ kind: "checkout", url: "https://mutescroll.xyz/checkout?_ptxn=txn_fake1" });
    expect(paddle.calls).toHaveLength(1);
    expect(paddle.calls[0]).toMatchObject({
      method: "POST",
      path: "/transactions",
      body: { items: [{ price_id: "pri_proyear", quantity: 1 }], discount_id: DISCOUNT, custom_data: { user_id: (await userOf(server, account)).id } },
    });
  });

  it("puts the discount on the open Pro yearly checkout, once", async () => {
    const { paddle, server, account } = await open();
    expect((await checkout(server, account, "pro")).status).toBe(200);
    const applied = await promo(server, account, FOUNDING, "txn_fake1");
    expect(applied.status).toBe(200);
    expect(applied.body).toEqual({ kind: "discount_applied" });
    expect(paddle.calls.at(-1)).toEqual({ method: "PATCH", path: "/transactions/txn_fake1", body: { discount_id: DISCOUNT } });
    expect((await promo(server, account, FOUNDING, "txn_fake1")).body).toEqual({ kind: "discount_applied" });
    expect(paddle.calls.filter((call) => call.method === "PATCH")).toHaveLength(1);
  });

  it.each(["billed", "paid", "completed", "past_due"])("never offers another checkout for a payment that is %s, whatever its plan", async (state) => {
    const { paddle, server, account } = await open();
    await checkout(server, account, "pro"); // txn_fake1
    await checkout(server, account, "creator"); // txn_fake2
    for (const transaction of paddle.transactions.values()) transaction.status = state;
    const writes = paddle.writes().length;
    for (const id of ["txn_fake1", "txn_fake2"]) {
      const refused = await promo(server, account, FOUNDING, id);
      expect(refused.status).toBe(409);
      expect(refused.body).toEqual(PAYMENT_STARTED);
    }
    expect(paddle.writes()).toHaveLength(writes);
  });

  it("gives one answer for another plan's checkout, someone else's, an unknown one and a cancelled one, and changes none", async () => {
    const { paddle, server, account } = await open();
    const other = await signUp(server);
    await checkout(server, account, "creator"); // txn_fake1
    await checkout(server, account, "pro", "month"); // txn_fake2
    await checkout(server, other, "pro"); // txn_fake3
    await checkout(server, account, "pro"); // txn_fake4
    await checkout(server, account, "pro"); // txn_fake5
    const cancelled = paddle.transactions.get("txn_fake4");
    const extra = paddle.transactions.get("txn_fake5");
    if (cancelled === undefined || extra === undefined) throw new Error("expected open checkouts");
    cancelled.status = "canceled";
    extra.priceIds.push("pri_creatoryear");
    const writes = paddle.writes().length;
    for (const id of ["txn_fake1", "txn_fake2", "txn_fake3", "txn_fake4", "txn_fake5", "txn_missing", "not-a-transaction"]) {
      const refused = await promo(server, account, FOUNDING, id);
      expect(refused.status).toBe(409);
      expect(refused.body).toEqual(NOT_APPLICABLE);
    }
    expect(paddle.writes()).toHaveLength(writes);
    // Paddle is never asked about a checkout that is not this account's.
    expect(paddle.calls.some((call) => call.method === "GET" && /txn_fake3|txn_missing/.test(call.path))).toBe(false);
  });

  it.each([
    ["discount_usage_limit_exceeded", 409, USED_UP],
    ["discount_expired", 404, NOT_FOUND],
    ["transaction_discount_not_found", 404, NOT_FOUND],
    ["transaction_discount_not_eligible", 409, NOT_APPLICABLE],
    ["transaction_immutable", 409, PAYMENT_STARTED],
    ["transaction_immutable_while_processing_payment", 409, PAYMENT_STARTED],
  ] as const)("maps Paddle's %s, with and without an open checkout", async (code, status, body) => {
    const { paddle, server, account } = await open();
    await checkout(server, account, "pro");
    paddle.discountError = { status: 400, code };
    for (const transactionId of ["txn_fake1", undefined]) {
      const refused = await promo(server, account, FOUNDING, transactionId);
      expect(refused.status).toBe(status);
      expect(refused.body).toEqual(body);
    }
  });

  it("keeps any other Paddle failure as the ordinary 502, without Paddle's text", async () => {
    const { paddle, server, account } = await open();
    await checkout(server, account, "pro");
    paddle.discountError = { status: 403, code: "forbidden" };
    const refused = [await promo(server, account, FOUNDING), await promo(server, account, FOUNDING, "txn_fake1")];
    paddle.discountError = undefined;
    paddle.outage = 500;
    refused.push(await promo(server, account, FOUNDING), await promo(server, account, FOUNDING, "txn_fake1"));
    for (const result of refused) {
      expect(result.status).toBe(502);
      expect(result.body.error.code).toBe("unavailable");
      expect(result.text).not.toContain("super-secret-body");
    }
  });

  it("sells the Founding Pass button as Pro yearly with the same discount, and says when all are taken", async () => {
    const { paddle, server, account } = await open();
    const made = await checkout(server, account, "founding");
    expect(made.status).toBe(200);
    expect(paddle.calls[0]?.body).toMatchObject({ items: [{ price_id: "pri_proyear", quantity: 1 }], discount_id: DISCOUNT });

    paddle.discountError = { status: 400, code: "discount_usage_limit_exceeded" };
    const taken = await checkout(server, account, "founding");
    expect(taken.status).toBe(409);
    expect(taken.body).toEqual({ error: { code: "promo_used_up", message: "All 100 Founding Passes are taken. Pro billed yearly is still available." } });
    // Pro billed yearly itself carries no discount, so it still opens.
    expect((await checkout(server, account, "pro")).status).toBe(200);
    expect(paddle.calls.at(-1)?.body).not.toHaveProperty("discount_id");

    paddle.discountError = { status: 400, code: "transaction_discount_not_found" };
    const broken = await checkout(server, account, "founding");
    expect(broken.status).toBe(503);
    expect(broken.body.error.code).toBe("billing_not_configured");
  });

  it("leaves the founding button on its own price when no discount is configured", async () => {
    const { paddle, server, account } = await open(PADDLE_ENV);
    expect((await checkout(server, account, "founding")).status).toBe(200);
    expect(paddle.calls[0]?.body.items).toEqual([{ price_id: "pri_found", quantity: 1 }]);
    expect(paddle.calls[0]?.body).not.toHaveProperty("discount_id");
    expect((await promo(server, account, FOUNDING)).body).toEqual(NOT_FOUND);
  });

  it("answers 503 when billing is not set up, or the catalog has no Pro yearly price", async () => {
    const { PADDLE_API_KEY: _key, ...noKey } = FOUNDING_ENV;
    for (const env of [noKey, { ...FOUNDING_ENV, PADDLE_PRICE_IDS: "pro=pri_pro" }]) {
      const { paddle, server, account } = await open(env);
      for (const transactionId of [undefined, "txn_any"]) {
        const refused = await promo(server, account, FOUNDING, transactionId);
        expect(refused.status).toBe(503);
        expect(refused.body.error.code).toBe("billing_not_configured");
      }
      expect(paddle.calls).toEqual([]);
    }
  });

  it("assigns Pro, yearly, when Paddle reports the discounted subscription", async () => {
    const { paddle, server, account } = await open();
    await promo(server, account, FOUNDING);
    const user = await userOf(server, account);
    const body = JSON.stringify({
      event_id: "evt_discounted",
      event_type: "subscription.activated",
      data: {
        id: "sub_discounted",
        status: "active",
        customer_id: "ctm_discounted",
        transaction_id: "txn_fake1",
        custom_data: paddle.calls[0]?.body.custom_data,
        billing_cycle: { interval: "year", frequency: 1 },
        discount: { id: DISCOUNT, starts_at: "2026-12-16T00:00:00Z", ends_at: null },
        items: [{ price: { id: "pri_proyear" }, quantity: 1 }],
      },
    });
    const ts = Math.floor(Date.now() / 1000);
    const h1 = createHmac("sha256", WEBHOOK_SECRET).update(`${ts}:${body}`).digest("hex");
    const sent = await api(server, "/v1/paddle/webhook", {
      method: "POST",
      body,
      headers: { "content-type": "application/json", "paddle-signature": `ts=${ts};h1=${h1}` },
    });
    expect(sent.status).toBe(200);
    expect(await server.ctx.stores.users.findById(user.id)).toMatchObject({ plan: "pro", billingInterval: "year", promoUnlimited: false });
  });
});

const REDIRECT = "https://chatgpt.com/connector/oauth/callback";

/** Connects the account the way an assistant does, and returns its access token for /mcp. */
async function oauthToken(server: RunningServer, account: AccountSession): Promise<string> {
  const registered = await api(server, "/oauth/register", {
    method: "POST",
    json: { client_name: "ChatGPT", redirect_uris: [REDIRECT], token_endpoint_auth_method: "none" },
  });
  const clientId = registered.body.client_id as string;
  const verifier = randomBytes(32).toString("base64url");
  const approved = await api(server, "/oauth/approve", {
    method: "POST",
    headers: sessionHeaders(account),
    json: {
      client_id: clientId,
      redirect_uri: REDIRECT,
      code_challenge: createHash("sha256").update(verifier).digest("base64url"),
      code_challenge_method: "S256",
      state: "promo-state",
      scope: "transcribe",
      resource: `${server.baseUrl}/mcp`,
    },
  });
  const code = new URL(approved.body.redirect_to as string).searchParams.get("code") ?? "";
  const token = await api(server, "/oauth/token", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "authorization_code", code, redirect_uri: REDIRECT, client_id: clientId, code_verifier: verifier }).toString(),
  });
  return token.body.access_token as string;
}

async function callTranscribe(server: RunningServer, token: string, id: string): Promise<any> {
  const result = await api(server, "/mcp", {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...bearer(token) },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "transcribe_video", arguments: { url: sampleUrl(id) } } }),
  });
  const payload = result.body ?? JSON.parse(/^data: (.*)$/m.exec(result.text)?.[1] ?? "{}");
  return payload.result.structuredContent;
}
