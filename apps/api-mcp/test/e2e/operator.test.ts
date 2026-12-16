import { randomUUID } from "node:crypto";

import { describe, expect, it } from "vitest";

import type { GoogleAuthClient } from "../../src/accounts/google-oauth.js";
import { UNLIMITED_ALLOWANCE_CREDITS } from "../../src/billing/billing.js";
import { periodKey, unlimitedPeriodKey } from "../../src/billing/period.js";
import { planDefinition } from "../../src/billing/plans.js";
import { FakeWorker } from "../helpers/fake-worker.js";
import { sampleUrl } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { setOperator } from "../helpers/operator.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, bearer, GOOD_PASSWORD, sessionHeaders, signUp, type AccountSession } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

const FLAG_SPELLINGS = ["is_operator", "isOperator", "operator"] as const;

async function userOf(server: RunningServer, account: AccountSession) {
  const user = await server.ctx.stores.users.findByEmail(account.email);
  if (user === undefined) throw new Error("account missing");
  return user;
}

describe.each(STORE_MODES)("operator account on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("cannot be created or switched on through sign-up, log-in, checkout or any other request body", async () => {
    const server = await start();
    for (const field of FLAG_SPELLINGS) {
      const email = `flag-${randomUUID()}@example.test`;
      const refused = await api(server, "/v1/auth/signup", { method: "POST", json: { email, password: GOOD_PASSWORD, [field]: true } });
      expect(refused.status).toBe(400);
      expect(await server.ctx.stores.users.findByEmail(email)).toBeUndefined();
    }

    const account = await signUp(server);
    expect((await userOf(server, account)).isOperator).toBe(false);
    for (const field of FLAG_SPELLINGS) {
      const login = await api(server, "/v1/auth/login", { method: "POST", json: { email: account.email, password: account.password, [field]: true } });
      expect(login.status).toBe(400);
      const checkout = await api(server, "/v1/checkout", { method: "POST", headers: sessionHeaders(account), json: { plan: "team", interval: "month", [field]: true } });
      expect(checkout.status).toBe(400);
      const transcription = await api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl("ooooooooooo"), [field]: true } });
      expect(transcription.status).toBe(400);
      // Query strings and headers are not read into the account either.
      await api(server, `/v1/me?${field}=true`, { headers: { cookie: account.cookie, [`x-${field.replace(/_/g, "-")}`]: "true" } });
    }
    for (const method of ["PATCH", "PUT", "POST"]) {
      const write = await api(server, "/v1/me", { method, headers: sessionHeaders(account), json: { is_operator: true } });
      expect(write.status).toBeGreaterThanOrEqual(400);
    }
    expect((await userOf(server, account)).isOperator).toBe(false);
  });

  it("stays off when a plan is assigned, as the Paddle webhook does, and stays on when the plan changes", async () => {
    const server = await start();
    const account = await signUp(server);
    const user = await userOf(server, account);
    await server.ctx.stores.users.setPlan(user.id, "team");
    await server.ctx.stores.users.setBillingInterval(user.id, "month");
    await server.ctx.stores.users.addBonusCredits(user.id, 500);
    await server.ctx.stores.users.addExtraSeat(user.id);
    expect((await userOf(server, account)).isOperator).toBe(false);

    await setOperator(server.ctx.stores, user.id);
    await server.ctx.stores.users.setPlan(user.id, "free");
    await server.ctx.stores.users.setBillingInterval(user.id, null);
    const after = await userOf(server, account);
    expect(after).toMatchObject({ isOperator: true, plan: "free", bonusCredits: 500, extraSeats: 1 });
  });

  it("keeps the plan name, seats and response shape of /v1/me, and does not expose the flag", async () => {
    const server = await start();
    const account = await signUp(server);
    const before = await api(server, "/v1/me", { headers: { cookie: account.cookie } });
    await setOperator(server.ctx.stores, (await userOf(server, account)).id);
    const me = await api(server, "/v1/me", { headers: { cookie: account.cookie } });
    expect(me.status).toBe(200);
    expect(Object.keys(me.body).sort()).toEqual(Object.keys(before.body).sort());
    expect(Object.keys(me.body.credits).sort()).toEqual(Object.keys(before.body.credits).sort());
    expect(me.text).not.toMatch(/operator/i);
    expect(before.body.unlimited).toBe(false);
    expect(me.body.unlimited).toBe(true);
    expect(me.body).toMatchObject({ plan: "free", billing_interval: null, seats: before.body.seats });
    expect(me.body.credits).toMatchObject({ allowance: UNLIMITED_ALLOWANCE_CREDITS, used: 0, bonus: 0, remaining: UNLIMITED_ALLOWANCE_CREDITS });
    expect(me.body.credits.resets_at).toBe(before.body.credits.resets_at);
  });

  it("is never refused for quota on REST, with the plan allowance spent", async () => {
    const server = await start();
    const account = await signUp(server);
    const user = await userOf(server, account);
    const monthly = planDefinition("free").monthlyCredits;
    const period = periodKey(server.ctx.now());
    await server.ctx.stores.ledger.reserve({ userId: user.id, jobId: "spent", runKey: `spent_${user.id}`, period, credits: monthly, allowance: monthly, now: server.ctx.now() });

    const refused = await api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl("ppppppppppp") } });
    expect(refused.status).toBe(402);
    expect(refused.body.error.code).toBe("quota_exceeded");

    await setOperator(server.ctx.stores, user.id);
    for (const id of ["ppppppppppp", "qqqqqqqqqqq", "rrrrrrrrrrr"]) {
      const made = await api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl(id) } });
      expect(made.status).toBe(200);
    }
    expect(await server.ctx.stores.ledger.used(user.id, unlimitedPeriodKey(server.ctx.now()))).toBeGreaterThan(0);
    expect(await server.ctx.stores.ledger.used(user.id, period)).toBe(monthly);

    // Switching the flag off again puts the account back on its plan's limits.
    await setOperator(server.ctx.stores, user.id, false);
    const again = await api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl("sssssssssss") } });
    expect(again.body.error.code).toBe("quota_exceeded");
  });

  it("lets an operator on the Free plan create and use an API key, on REST and on MCP", async () => {
    const server = await start();
    const account = await signUp(server);
    const user = await userOf(server, account);
    expect((await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(account) })).status).toBe(403);

    await setOperator(server.ctx.stores, user.id);
    const created = await api(server, "/v1/api-keys", { method: "POST", headers: sessionHeaders(account) });
    expect(created.status).toBe(201);
    const key = created.body.key as string;
    const me = await api(server, "/v1/me", { headers: bearer(key) });
    expect(me.status).toBe(200);
    expect(me.body.plan).toBe("free");
    expect((await mcpToolsList(server, key)).status).toBe(200);

    // Without the flag the key is refused exactly like an unknown key, and the row stays.
    await setOperator(server.ctx.stores, user.id, false);
    const refused = await api(server, "/v1/me", { headers: bearer(key) });
    const unknown = await api(server, "/v1/me", { headers: bearer(`msk_${"b".repeat(43)}`) });
    expect(refused.status).toBe(401);
    expect(refused.body).toEqual(unknown.body);
    expect((await mcpToolsList(server, key)).status).toBe(401);
    expect(await server.ctx.stores.apiKeys.listForUser(user.id)).toHaveLength(1);
  });

  it("creates a Google sign-in account without the flag, whatever the identity carries", async () => {
    const identity = { subject: "google-operator", email: "google-operator@example.test", emailVerified: true, isOperator: true, is_operator: true };
    const google: GoogleAuthClient = {
      configured: true,
      authorizationUrl: (request) => `https://accounts.google.com/o/oauth2/v2/auth?state=${encodeURIComponent(request.state)}`,
      exchangeCode: async () => identity,
    };
    const server = await start({ GOOGLE_OAUTH_CLIENT_ID: "test-google-client", GOOGLE_OAUTH_CLIENT_SECRET: "test-google-secret-value" }, new FakeWorker(), { google });
    const started = await fetch(`${server.baseUrl}/v1/auth/google?mode=signup&next=/account`, { redirect: "manual" });
    const state = new URL(started.headers.get("location") ?? "").searchParams.get("state");
    const cookie = started.headers.getSetCookie().find((line) => line.startsWith("ms_google_tx="));
    if (state === null || cookie === undefined) throw new Error("Google start did not return state");
    const done = await fetch(`${server.baseUrl}/v1/auth/google/callback?code=good-code&state=${encodeURIComponent(state)}&is_operator=true`, {
      redirect: "manual",
      headers: { cookie: cookie.split(";")[0] ?? "" },
    });
    expect(done.status).toBe(302);
    const created = await server.ctx.stores.users.findByEmail("google-operator@example.test");
    expect(created).toMatchObject({ plan: "free", isOperator: false });
  });
});

function mcpToolsList(server: RunningServer, key: string): Promise<Response> {
  return fetch(`${server.baseUrl}/mcp`, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json, text/event-stream", authorization: `Bearer ${key}` },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
  });
}
