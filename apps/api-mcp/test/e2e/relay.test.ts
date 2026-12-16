import { existsSync } from "node:fs";

import { describe, expect, it } from "vitest";

import { periodKey, unlimitedPeriodKey } from "../../src/billing/period.js";
import { runMaintenance } from "../../src/context.js";
import type { OutboundMail } from "../../src/mail/gmail.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import type { WorkerTranscript } from "../../src/worker/transcript-schema.js";
import { FakeWorker, delay } from "../helpers/fake-worker.js";
import { mp4Bytes, sampleUrl, transcriptFixture } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { setOperator } from "../helpers/operator.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, bearer, sessionHeaders, signUp, type AccountSession, type ApiResult } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";
import { call, openSession, waitForStatus } from "./helpers.js";

const TOKEN = "relay-token-0123456789abcdefghijklmnop";
const RELAY_ENV = { RELAY_TOKEN: TOKEN, RELAY_POLL_SECONDS: "1" };

/** What the worker returns for a file: the file's own name, no author, the probed length. */
function fileTranscript(durationSeconds = 60): WorkerTranscript {
  const base = transcriptFixture(durationSeconds);
  return { ...base, source: { platform: "upload", content_type: null, title: "upload.m4a", author: null, duration_seconds: durationSeconds } };
}

/** The server is blocked on every link; a file (what the relay hands back) transcribes. */
function blockedWorker(fileSeconds = 60, code: "blocked_bot_check" | "retrieval_failed" = "blocked_bot_check", reason = "bot_check"): FakeWorker {
  return new FakeWorker(async (request) => {
    if (request.target.kind === "url") throw new MediaWorkerError(code, reason);
    return fileTranscript(fileSeconds);
  });
}

function next(server: RunningServer, token = TOKEN): Promise<ApiResult> {
  return api(server, "/v1/relay/next", { headers: bearer(token) });
}

function upload(server: RunningServer, jobId: string, headers: Record<string, string> = {}, token = TOKEN): Promise<ApiResult> {
  return api(server, `/v1/relay/jobs/${jobId}/result`, {
    method: "POST",
    body: mp4Bytes(),
    headers: { ...bearer(token), "content-type": "audio/mp4", "x-filename": "audio.m4a", ...headers },
  });
}

function fail(server: RunningServer, jobId: string, json: unknown, token = TOKEN): Promise<ApiResult> {
  return api(server, `/v1/relay/jobs/${jobId}/fail`, { method: "POST", headers: bearer(token), json });
}

function transcribe(server: RunningServer, id: string, session?: AccountSession, extra: Record<string, unknown> = {}): Promise<ApiResult> {
  const headers = session === undefined ? {} : sessionHeaders(session);
  return api(server, "/v1/transcriptions", { method: "POST", headers, json: { url: sampleUrl(id), ...extra } });
}

async function eventually(check: () => Promise<boolean> | boolean, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(10, undefined);
  }
}

async function finished(server: RunningServer, jobId: string, headers: Record<string, string> = {}): Promise<ApiResult> {
  let result = await api(server, `/v1/transcriptions/${jobId}`, { headers });
  for (let i = 0; i < 200 && result.status === 202; i += 1) {
    await delay(15, undefined);
    result = await api(server, `/v1/transcriptions/${jobId}`, { headers });
  }
  return result;
}

async function userId(server: RunningServer, session: AccountSession): Promise<string> {
  const user = await server.ctx.stores.users.findByEmail(session.email);
  if (user === undefined) throw new Error("account missing");
  return user.id;
}

async function usedBy(server: RunningServer, session: AccountSession): Promise<number> {
  const { ledger } = server.ctx.stores;
  const id = await userId(server, session);
  const now = server.ctx.now();
  return (await ledger.used(id, periodKey(now))) + (await ledger.used(id, unlimitedPeriodKey(now)));
}

async function outcomes(server: RunningServer): Promise<Array<{ outcome: string; count: number }>> {
  return (await server.ctx.stores.jobOutcomes.listSince("2000-01-01")).map(({ outcome, count }) => ({ outcome, count }));
}

/** Starts a long poll, then a blocked request. Returns the poll's assignment and the request's answer. */
async function handOff(server: RunningServer, id: string, session?: AccountSession, extra: Record<string, unknown> = {}) {
  const poll = next(server);
  await eventually(() => server.ctx.relay.waitingPolls === 1);
  const started = await transcribe(server, id, session, extra);
  const assignment = await poll;
  return { started, assignment };
}

describe.each(STORE_MODES)("home relay on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("is invisible when RELAY_TOKEN is unset: today's blocked answer, and every relay path is 404", async () => {
    const worker = blockedWorker();
    const server = await start({}, worker);
    const result = await transcribe(server, "relayoff001");
    expect(result.status).toBe(502);
    expect(result.body.error.code).toBe("blocked_bot_check");
    expect(result.body.error.upload_url).toMatch(new RegExp(`^${server.baseUrl}/upload/`));
    expect(worker.requests).toHaveLength(1);
    expect((await next(server)).status).toBe(404);
    expect((await api(server, "/v1/relay/next")).status).toBe(404);
    expect((await upload(server, "job_x")).status).toBe(404);
    expect((await fail(server, "job_x", { code: "unavailable", reason: "x" })).status).toBe(404);
    expect((await api(server, "/v1/relay/jobs/job_x/result")).status).toBe(404);
    await eventually(async () => (await outcomes(server)).length === 1);
    expect(await outcomes(server)).toEqual([{ outcome: "blocked_bot_check", count: 1 }]);
  });

  it("gives today's answer when the relay is configured but has not polled", async () => {
    const server = await start(RELAY_ENV, blockedWorker());
    const result = await transcribe(server, "relayoff002");
    expect(result.status).toBe(502);
    expect(result.body.error.code).toBe("blocked_bot_check");
    expect(result.body.error.upload_url).toBeDefined();
  });

  it("refuses a missing or wrong token with 401 and never echoes it", async () => {
    const server = await start(RELAY_ENV, blockedWorker());
    expect((await api(server, "/v1/relay/next")).status).toBe(401);
    const wrong = await next(server, "x".repeat(40));
    expect(wrong.status).toBe(401);
    expect(wrong.text).not.toContain(TOKEN);
    expect((await upload(server, "job_x", {}, "y".repeat(40))).status).toBe(401);
    expect((await fail(server, "job_x", { code: "unavailable", reason: "x" }, "z".repeat(40))).status).toBe(401);
  });

  it("answers 204 when nothing is waiting", async () => {
    const server = await start(RELAY_ENV, blockedWorker());
    const empty = await next(server);
    expect(empty.status).toBe(204);
    expect(empty.text).toBe("");
  });

  it("hands a blocked anonymous job to the relay, runs the audio under the same hold, and charges once", async () => {
    const worker = blockedWorker();
    const server = await start(RELAY_ENV, worker);
    const { started, assignment } = await handOff(server, "relayanon01", undefined, { language: "de" });
    expect(started.status).toBe(202);
    const jobId = started.body.job_id as string;
    expect(assignment.status).toBe(200);
    expect(assignment.body).toEqual({ job_id: jobId, url: sampleUrl("relayanon01"), language: "de", max_seconds: 600 });
    expect((await api(server, `/v1/transcriptions/${jobId}`)).status).toBe(202);
    expect(server.ctx.quota.remaining("127.0.0.1")).toBe(4);

    const accepted = await upload(server, jobId, {
      "x-relay-title": encodeURIComponent("Ένα βίντεο\u0007 με τίτλο"),
      "x-relay-author": encodeURIComponent("Someone"),
      "x-relay-duration": "61.5",
    });
    expect(accepted.status).toBe(202);
    expect(accepted.body).toEqual({ status: "accepted" });

    const done = await finished(server, jobId);
    expect(done.status).toBe(200);
    expect(done.body.transcription).toMatchObject({
      metadata: { platform: "public", content_type: "video", title: "Ένα βίντεο με τίτλο", author: "Someone", duration_seconds: 60 },
      method: "asr",
      credits_charged: 1,
    });
    expect(worker.requests).toHaveLength(2);
    const fileRequest = worker.requests[1];
    expect(fileRequest).toMatchObject({ target: { kind: "file" }, language: "de", maxSeconds: 600 });
    await eventually(() => fileRequest?.target.kind === "file" && !existsSync(fileRequest.target.path));
    await eventually(async () => (await outcomes(server)).length === 1);
    expect(server.ctx.quota.remaining("127.0.0.1")).toBe(4);
    expect(await outcomes(server)).toEqual([{ outcome: "succeeded", count: 1 }]);

    // The job is over: a second result or failure is refused.
    expect((await upload(server, jobId)).status).toBe(409);
    expect((await fail(server, jobId, { code: "unavailable", reason: "gone" })).status).toBe(409);
  });

  it("charges an account exactly once through the relay", async () => {
    const server = await start(RELAY_ENV, blockedWorker(1500));
    const account = await signUp(server);
    const { started, assignment } = await handOff(server, "relayacct01", account);
    const jobId = started.body.job_id as string;
    expect(assignment.body.job_id).toBe(jobId);
    expect((await upload(server, jobId)).status).toBe(202);
    const done = await finished(server, jobId, { cookie: account.cookie });
    expect(done.body.transcription.credits_charged).toBe(3);
    await eventually(async () => (await usedBy(server, account)) === 3);
    await delay(50, undefined);
    expect(await usedBy(server, account)).toBe(3);
  });

  it("charges a team member's run to the team owner, once", async () => {
    const sent: OutboundMail[] = [];
    const mailer = { configured: true as const, async send(mail: OutboundMail) { sent.push(mail); } };
    const server = await start(RELAY_ENV, blockedWorker(), { mailer });
    const owner = await signUp(server);
    await server.ctx.stores.users.setPlan(await userId(server, owner), "team");
    const member = await signUp(server);
    await server.ctx.stores.users.markEmailVerified(await userId(server, member), Date.now());
    expect((await api(server, "/v1/team/invites", { method: "POST", headers: sessionHeaders(owner), json: { email: member.email } })).status).toBe(201);
    const token = /token=([A-Za-z0-9_-]+)/.exec(sent.at(-1)?.text ?? "")?.[1] ?? "";
    expect((await api(server, "/v1/team/accept", { method: "POST", headers: sessionHeaders(member), json: { token } })).status).toBe(200);

    const { started } = await handOff(server, "relayteam01", member);
    const jobId = started.body.job_id as string;
    expect((await upload(server, jobId)).status).toBe(202);
    expect((await finished(server, jobId, { cookie: member.cookie })).status).toBe(200);
    await eventually(async () => (await usedBy(server, owner)) === 1);
    expect(await usedBy(server, member)).toBe(0);
  });

  it("runs an operator's job with the operator's length limit", async () => {
    const worker = blockedWorker();
    const server = await start(RELAY_ENV, worker);
    const operator = await signUp(server);
    await setOperator(server.ctx.stores, await userId(server, operator));
    const { started, assignment } = await handOff(server, "relayoper01", operator);
    expect(assignment.body.max_seconds).toBe(server.ctx.config.mediaMaxSeconds);
    const jobId = started.body.job_id as string;
    expect((await upload(server, jobId)).status).toBe(202);
    expect((await finished(server, jobId, { cookie: operator.cookie })).status).toBe(200);
    await eventually(async () => (await usedBy(server, operator)) === 1);
  });

  it("fails the job with the relay's code, offers the upload link, and charges nothing", async () => {
    const server = await start(RELAY_ENV, blockedWorker());
    const { started } = await handOff(server, "relayfail01");
    const jobId = started.body.job_id as string;

    expect((await fail(server, jobId, { code: "not_a_code", reason: "x" })).status).toBe(400);
    expect((await fail(server, jobId, { code: "unavailable", reason: "Has Spaces" })).status).toBe(400);
    expect((await fail(server, jobId, { code: "unavailable" })).status).toBe(400);
    const failed = await fail(server, jobId, { code: "unavailable", reason: "http_404" });
    expect(failed.status).toBe(200);

    const result = await api(server, `/v1/transcriptions/${jobId}`);
    expect(result.body.status).toBe("failed");
    expect(result.body.error.code).toBe("unavailable");
    expect(result.body.error.upload_url).toMatch(new RegExp(`^${server.baseUrl}/upload/`));
    await eventually(() => server.ctx.quota.remaining("127.0.0.1") === 5);
    await eventually(async () => (await outcomes(server)).length === 1);
    expect(await outcomes(server)).toEqual([{ outcome: "unavailable", count: 1 }]);
    expect((await upload(server, jobId)).status).toBe(409);
  });

  it("refuses a result for a job that was never handed to the relay", async () => {
    const server = await start(RELAY_ENV, new FakeWorker());
    expect((await upload(server, "job_unknown")).status).toBe(404);
    const done = await transcribe(server, "relaynone01");
    expect(done.status).toBe(200);
    expect((await upload(server, done.body.job_id)).status).toBe(409);
    expect((await fail(server, done.body.job_id, { code: "unavailable", reason: "x" })).status).toBe(409);
  });

  it("rejects audio that is not a supported media file and keeps waiting", async () => {
    const server = await start(RELAY_ENV, blockedWorker());
    const { started } = await handOff(server, "relaybad001");
    const jobId = started.body.job_id as string;
    const bad = await api(server, `/v1/relay/jobs/${jobId}/result`, {
      method: "POST",
      body: Buffer.from("not media at all"),
      headers: { ...bearer(TOKEN), "content-type": "audio/mp4", "x-filename": "audio.m4a" },
    });
    expect(bad.status).toBe(415);
    expect((await upload(server, jobId)).status).toBe(202);
    expect((await finished(server, jobId)).status).toBe(200);
  });

  it("falls back to blocked_bot_check when the relay never claims the job", async () => {
    const server = await start({ ...RELAY_ENV, RELAY_CLAIM_TIMEOUT_SECONDS: "1", TOOL_WAIT_MS: "20" }, blockedWorker());
    expect((await next(server)).status).toBe(204);
    const started = await transcribe(server, "relayclaim1");
    expect(started.status).toBe(202);
    const result = await finished(server, started.body.job_id);
    expect(result.body.status).toBe("failed");
    expect(result.body.error.code).toBe("blocked_bot_check");
    expect(result.body.error.upload_url).toBeDefined();
    await eventually(() => server.ctx.quota.remaining("127.0.0.1") === 5);
    await eventually(async () => (await outcomes(server)).length === 1);
    expect(await outcomes(server)).toEqual([{ outcome: "blocked_bot_check", count: 1 }]);
  });

  it("also takes a link the host rate-limited (HTTP 429), and falls back to that same failure", async () => {
    const server = await start(RELAY_ENV, blockedWorker(60, "retrieval_failed", "http_429"));
    const { started, assignment } = await handOff(server, "relay429ok1");
    expect(assignment.status).toBe(200);
    expect((await upload(server, started.body.job_id as string)).status).toBe(202);
    expect((await finished(server, started.body.job_id)).body.status).toBe("completed");

    const late = await start({ ...RELAY_ENV, RELAY_CLAIM_TIMEOUT_SECONDS: "1", TOOL_WAIT_MS: "20" }, blockedWorker(60, "retrieval_failed", "http_429"));
    expect((await next(late)).status).toBe(204);
    const pending = await transcribe(late, "relay429late");
    expect(pending.status).toBe(202);
    const result = await finished(late, pending.body.job_id);
    expect(result.body.error.code).toBe("retrieval_failed");
  });

  it("does not take other retrieval failures", async () => {
    const server = await start(RELAY_ENV, blockedWorker(60, "retrieval_failed", "unsupported_site"));
    expect((await next(server)).status).toBe(204);
    const result = await transcribe(server, "relaynot429");
    expect(result.body.error?.code ?? result.body.status).toBe("retrieval_failed");
  });

  it("falls back to blocked_bot_check when a claimed job has no result by the deadline", async () => {
    let skew = 0;
    const server = await start(RELAY_ENV, blockedWorker(), { now: () => Date.now() + skew });
    const { started } = await handOff(server, "relayresult");
    const jobId = started.body.job_id as string;
    skew += 599_000;
    await runMaintenance(server.ctx);
    expect((await api(server, `/v1/transcriptions/${jobId}`)).status).toBe(202);
    skew += 2_000;
    await runMaintenance(server.ctx);
    const result = await api(server, `/v1/transcriptions/${jobId}`);
    expect(result.body.status).toBe("failed");
    expect(result.body.error.code).toBe("blocked_bot_check");
    await eventually(() => server.ctx.quota.remaining("127.0.0.1") === 5);
    expect((await upload(server, jobId)).status).toBe(409);
  });

  it("gives today's answer once the hourly cap is reached, and to a second job while one is claimed", async () => {
    const server = await start({ ...RELAY_ENV, RELAY_MAX_PER_HOUR: "1" }, blockedWorker());
    const { started } = await handOff(server, "relaycap001");
    // While the first job is claimed, the relay is busy: a second blocked job is not handed off.
    const busy = await transcribe(server, "relaybusy01");
    expect(busy.status).toBe(502);
    expect(busy.body.error.code).toBe("blocked_bot_check");
    expect((await upload(server, started.body.job_id)).status).toBe(202);
    expect((await finished(server, started.body.job_id)).status).toBe(200);

    const poll = next(server);
    const capped = await transcribe(server, "relaycap002");
    expect(capped.status).toBe(502);
    expect(capped.body.error.code).toBe("blocked_bot_check");
    expect(capped.body.error.upload_url).toBeDefined();
    expect((await poll).status).toBe(204);
  });
});

describe("home relay through MCP", () => {
  it("shows processing while the relay works, then the completed transcript", async () => {
    const session = await openSession({ ...RELAY_ENV, TOOL_WAIT_MS: "50" }, blockedWorker());
    try {
      const poll = next(session.server);
      await eventually(() => session.server.ctx.relay.waitingPolls === 1);
      const started = await call(session, "transcribe_video", { url: sampleUrl("relaymcp001") });
      expect(started.output.status).toBe("processing");
      const jobId = (started.output as { job_id: string }).job_id;
      expect((await poll).body.job_id).toBe(jobId);
      const pending = await call(session, "get_transcription", { job_id: jobId });
      expect(pending.output.status).toBe("processing");
      expect((await upload(session.server, jobId, { "x-relay-title": "Demo%20title" })).status).toBe(202);
      const done = await waitForStatus(session, jobId, "completed");
      expect(done).toMatchObject({ status: "completed", source: { platform: "public", title: "Demo title" }, method: "asr" });
    } finally {
      await session.close();
    }
  });
});
