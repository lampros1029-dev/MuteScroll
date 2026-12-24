import { createHash, randomBytes } from "node:crypto";

import { describe, expect, it } from "vitest";

import { sampleUrl } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, bearer, createKey, sessionHeaders, signUp, type AccountSession } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

const REDIRECT = "https://chatgpt.com/connector/oauth/callback";
const MISSING_JOB = "job_00000000-0000-0000-0000-000000000000";

async function transcribe(server: RunningServer, account: AccountSession, id: string) {
  return api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl(id) } });
}

/** Connects the account the way an assistant does, and returns its access token. */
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
      state: "delete-scope-state",
      scope: "transcribe",
      resource: `${server.baseUrl}/mcp`,
    },
  });
  const code = new URL(approved.body.redirect_to as string).searchParams.get("code") ?? "";
  const token = await api(server, "/oauth/token", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      code,
      redirect_uri: REDIRECT,
      client_id: clientId,
      code_verifier: verifier,
    }).toString(),
  });
  return token.body.access_token as string;
}

describe.each(STORE_MODES)("DELETE /v1/transcriptions/:id scope on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("refuses an OAuth bearer with 403 insufficient_scope before the job lookup", async () => {
    const server = await start();
    const account = await signUp(server);
    const made = await transcribe(server, account, "deletescope1");
    expect(made.status).toBe(200);
    const jobId = made.body.job_id as string;
    const token = await oauthToken(server, account);

    const existing = await api(server, `/v1/transcriptions/${jobId}`, { method: "DELETE", headers: bearer(token) });
    expect(existing.status).toBe(403);
    expect(existing.body.error.code).toBe("insufficient_scope");

    const missing = await api(server, `/v1/transcriptions/${MISSING_JOB}`, { method: "DELETE", headers: bearer(token) });
    expect(missing.status).toBe(403);
    expect(missing.body.error.code).toBe("insufficient_scope");

    expect((await api(server, `/v1/transcriptions/${jobId}`, { headers: { cookie: account.cookie } })).status).toBe(200);
  });

  it("lets a cookie session delete a finished job and answers 404 for an unknown id", async () => {
    const server = await start();
    const account = await signUp(server);
    const made = await transcribe(server, account, "deletescope2");
    expect(made.status).toBe(200);
    const jobId = made.body.job_id as string;

    const deleted = await api(server, `/v1/transcriptions/${jobId}`, { method: "DELETE", headers: sessionHeaders(account) });
    expect(deleted.status).toBe(204);
    expect((await api(server, `/v1/transcriptions/${jobId}`, { headers: { cookie: account.cookie } })).status).toBe(404);

    const missing = await api(server, `/v1/transcriptions/${MISSING_JOB}`, { method: "DELETE", headers: sessionHeaders(account) });
    expect(missing.status).toBe(404);
    expect(missing.body.error.code).toBe("not_found");
  });

  it("lets a Team API key delete a finished job and answers 404 for an unknown id", async () => {
    const server = await start();
    const account = await signUp(server);
    const key = await createKey(server, account);
    const made = await transcribe(server, account, "deletescope3");
    expect(made.status).toBe(200);
    const jobId = made.body.job_id as string;

    const deleted = await api(server, `/v1/transcriptions/${jobId}`, { method: "DELETE", headers: bearer(key.key) });
    expect(deleted.status).toBe(204);
    expect((await api(server, `/v1/transcriptions/${jobId}`, { headers: bearer(key.key) })).status).toBe(404);

    const missing = await api(server, `/v1/transcriptions/${MISSING_JOB}`, { method: "DELETE", headers: bearer(key.key) });
    expect(missing.status).toBe(404);
    expect(missing.body.error.code).toBe("not_found");
  });
});
