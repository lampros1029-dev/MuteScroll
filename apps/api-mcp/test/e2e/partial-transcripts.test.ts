import { describe, expect, it } from "vitest";

import { planDefinition } from "../../src/billing/plans.js";
import { periodKey } from "../../src/billing/period.js";
import { runMaintenance } from "../../src/context.js";
import { toolOutputSchema } from "../../src/mcp/schemas.js";
import { MediaWorkerError } from "../../src/worker/errors.js";
import { delay, FakeWorker, recordingOf, type WorkerBehaviour } from "../helpers/fake-worker.js";
import { mp4Bytes, sampleUrl } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, bearer, sessionHeaders, signUp, type AccountSession, type ApiResult } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";
import { call, openSession } from "./helpers.js";

const TOKEN = "relay-token-0123456789abcdefghijklmnop";
const RELAY_ENV = { RELAY_TOKEN: TOKEN, RELAY_POLL_SECONDS: "1" };
const LONG = 8043;

function ask(server: RunningServer, id: string, session?: AccountSession): Promise<ApiResult> {
  return api(server, "/v1/transcriptions", { method: "POST", headers: session === undefined ? {} : sessionHeaders(session), json: { url: sampleUrl(id) } });
}

async function read(server: RunningServer, jobId: string, session?: AccountSession): Promise<ApiResult> {
  const headers: Record<string, string> = session === undefined ? {} : { cookie: session.cookie };
  let result = await api(server, `/v1/transcriptions/${jobId}`, { headers });
  for (let i = 0; i < 200 && result.status === 202; i += 1) {
    await delay(15, undefined);
    result = await api(server, `/v1/transcriptions/${jobId}`, { headers });
  }
  return result;
}

async function remaining(server: RunningServer, session: AccountSession): Promise<number> {
  return (await api(server, "/v1/me", { headers: { cookie: session.cookie } })).body.credits.remaining;
}

async function eventually(check: () => Promise<boolean> | boolean, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(10, undefined);
  }
}

/** Puts the account on a plan and leaves it exactly `credits` for this month. */
async function setPlan(server: RunningServer, session: AccountSession, plan: "free" | "creator" | "pro", credits: number): Promise<void> {
  const user = await server.ctx.stores.users.findByEmail(session.email);
  if (user === undefined) throw new Error("account missing");
  await server.ctx.stores.users.setPlan(user.id, plan);
  const now = server.ctx.now();
  const allowance = planDefinition(plan).monthlyCredits;
  const spend = allowance - (await server.ctx.stores.ledger.used(user.id, periodKey(now))) - credits;
  if (spend > 0) {
    await server.ctx.stores.ledger.reserve({ userId: user.id, jobId: "job_x", runKey: `spend_${plan}_${credits}`, period: periodKey(now), credits: spend, allowance, now });
  }
}

describe.each(STORE_MODES)("partial transcripts on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("gives a Free account the first ten minutes of a long link, marked and charged as such", async () => {
    const server = await start({}, new FakeWorker(recordingOf(LONG)));
    const account = await signUp(server);
    const result = await ask(server, "long1", account);
    expect(result.status).toBe(200);
    expect(result.body.transcription).toMatchObject({
      metadata: { duration_seconds: LONG },
      credits_charged: 1,
      partial: { transcribed_seconds: 600, total_seconds: LONG, limited_by: "length", can_continue: false },
    });
    expect(result.body.transcription).not.toHaveProperty("limit_seconds");
    expect(await remaining(server, account)).toBe(19);
    const read1 = await read(server, result.body.job_id, account);
    expect(read1.body.transcription.partial).toEqual(result.body.transcription.partial);
  });

  it("says partial: null for a complete transcript, and leaves can_continue out of the JSON export", async () => {
    const server = await start({}, new FakeWorker(recordingOf(300)));
    const complete = await ask(server, "short1");
    expect(complete.body.transcription.partial).toBeNull();

    const long = await start({}, new FakeWorker(recordingOf(LONG)));
    const partial = await ask(long, "long2");
    const file = await api(long, `/v1/transcriptions/${partial.body.job_id}/export?format=json`);
    expect(JSON.parse(file.text).partial).toEqual({ transcribed_seconds: 600, total_seconds: LONG, limited_by: "length" });
  });

  it("stops at the remaining credits, then continues the same job for the difference once there are more", async () => {
    const worker = new FakeWorker(recordingOf(3000));
    const server = await start({}, worker);
    const account = await signUp(server);
    await setPlan(server, account, "creator", 2);
    const first = await ask(server, "long3", account);
    expect(first.body.transcription).toMatchObject({ credits_charged: 2, partial: { transcribed_seconds: 1200, limited_by: "credits", can_continue: false } });
    expect(await remaining(server, account)).toBe(0);

    // Nothing left: asking again gives the stored partial, not an error, and runs nothing.
    const same = await ask(server, "long3", account);
    expect(same.status).toBe(200);
    expect(same.body).toEqual(first.body);
    expect(worker.requests).toHaveLength(1);

    await setPlan(server, account, "pro", 50);
    expect((await read(server, first.body.job_id, account)).body.transcription.partial.can_continue).toBe(true);
    const rest = await ask(server, "long3", account);
    expect(rest.body).toMatchObject({ status: "completed", job_id: first.body.job_id, transcription: { credits_charged: 5, partial: null } });
    expect(await remaining(server, account)).toBe(47);
    expect(worker.requests).toHaveLength(2);
  });

  it("reads as far as plan and pack credits reach, and continues with a new pack for the difference", async () => {
    const server = await start({}, new FakeWorker(recordingOf(3000)));
    const account = await signUp(server);
    const { users, ledger } = server.ctx.stores;
    const user = await users.findByEmail(account.email);
    if (user === undefined) throw new Error("account missing");
    await users.setPlan(user.id, "creator");
    const allowance = planDefinition("creator").monthlyCredits;
    const now = server.ctx.now();
    const spent = { userId: user.id, jobId: "job_x", runKey: "spent", period: periodKey(now), now };
    await ledger.reserve({ ...spent, credits: 1, allowance });
    await ledger.settle({ ...spent, reserved: 1, charged: allowance - 1 });
    await users.addBonusCredits(user.id, 2);
    const packLeft = async () => (await users.findById(user.id))?.bonusCredits;

    const first = await ask(server, "pack1", account);
    expect(first.body.transcription).toMatchObject({ credits_charged: 3, partial: { transcribed_seconds: 1800, limited_by: "credits", can_continue: false } });
    // The answer can come a moment before the charge.
    await eventually(async () => (await packLeft()) === 0);
    expect(await remaining(server, account)).toBe(0);

    await users.addBonusCredits(user.id, 500);
    const rest = await ask(server, "pack1", account);
    expect(rest.body).toMatchObject({ job_id: first.body.job_id, transcription: { credits_charged: 5, partial: null } });
    await eventually(async () => (await packLeft()) === 498);
    expect(await remaining(server, account)).toBe(498);
  });

  it("says which language was asked for, so the same job can be continued in it", async () => {
    const worker = new FakeWorker(recordingOf(3000));
    const server = await start({}, worker);
    const account = await signUp(server);
    await setPlan(server, account, "creator", 2);
    const request = (language: string) => api(server, "/v1/transcriptions", { method: "POST", headers: sessionHeaders(account), json: { url: sampleUrl("lang1"), language } });
    const first = await request("el");
    expect(first.body.transcription.partial.language).toBe("el");
    await setPlan(server, account, "pro", 50);
    const seen = await read(server, first.body.job_id, account);
    expect(seen.body.transcription.partial).toMatchObject({ can_continue: true, language: "el" });
    const rest = await request(seen.body.transcription.partial.language);
    expect(rest.body).toMatchObject({ job_id: first.body.job_id, transcription: { credits_charged: 5, partial: null } });
    expect(await remaining(server, account)).toBe(47);
    expect(worker.requests.map((r) => r.language)).toEqual(["el", "el"]);
  });

  it("goes back to the partial when continuing fails, and counts one failed run", async () => {
    let blocked = false;
    const behaviour: WorkerBehaviour = async (request, index) => {
      if (blocked) throw new MediaWorkerError("unavailable");
      return recordingOf(3000)(request, index);
    };
    const server = await start({}, new FakeWorker(behaviour));
    const account = await signUp(server);
    const first = await ask(server, "long4", account);
    await setPlan(server, account, "creator", 50);
    blocked = true;
    const again = await ask(server, "long4", account);
    expect(again.status).toBe(200);
    expect(again.body.transcription).toMatchObject({ transcript_text: first.body.transcription.transcript_text, credits_charged: 1, partial: { transcribed_seconds: 600, can_continue: true } });
    expect(await remaining(server, account)).toBe(50);
  });

  it("starts one continued run for simultaneous requests and charges it once", async () => {
    const worker = new FakeWorker(recordingOf(3000));
    const server = await start({ TOOL_WAIT_MS: "2000" }, worker);
    const account = await signUp(server);
    const first = await ask(server, "long5", account);
    await setPlan(server, account, "creator", 50);
    worker.setBehaviour(recordingOf(3000, 60));
    const answers = await Promise.all(Array.from({ length: 4 }, () => ask(server, "long5", account)));
    expect(new Set(answers.map((answer) => answer.body.job_id))).toEqual(new Set([first.body.job_id]));
    expect(worker.requests).toHaveLength(2);
    await eventually(async () => (await remaining(server, account)) === 46);
  });

  it("stops an upload at the credits that are left and never offers to continue it", async () => {
    const server = await start({}, new FakeWorker(async (request, index) => {
      const result = await recordingOf(LONG)(request, index);
      return { ...result, source: { ...result.source, platform: "upload" } };
    }));
    const account = await signUp(server);
    await setPlan(server, account, "creator", 2);
    const sent = await api(server, "/v1/uploads", {
      method: "POST",
      body: mp4Bytes(),
      headers: { ...sessionHeaders(account), "content-type": "video/mp4", "x-filename": "clip.mp4" },
    });
    expect(sent.status).toBe(202);
    await read(server, sent.body.job_id, account);
    await setPlan(server, account, "pro", 100);
    const done = await read(server, sent.body.job_id, account);
    expect(done.body.transcription).toMatchObject({ credits_charged: 2, partial: { transcribed_seconds: 1200, total_seconds: LONG, limited_by: "credits", can_continue: false } });
  });
});

describe("partial transcripts through the home relay", () => {
  const start = serverStarter(STORE_MODES[0]!);

  /** Links are blocked here; a file the relay sends is `fileSeconds` long. */
  function relayWorker(fileSeconds: number | null, state = { blocked: true }): FakeWorker {
    return new FakeWorker(async (request, index) => {
      if (request.target.kind === "url") {
        if (state.blocked) throw new MediaWorkerError("blocked_bot_check", "bot_check");
        return recordingOf(LONG)(request, index);
      }
      const result = await recordingOf(fileSeconds ?? 60)(request, index);
      return { ...result, source: { platform: "upload", title: "upload.mp3", duration_seconds: fileSeconds } };
    });
  }

  async function handOff(server: RunningServer, id: string, session?: AccountSession) {
    const poll = api(server, "/v1/relay/next", { headers: bearer(TOKEN) });
    await eventually(() => server.ctx.relay.waitingPolls === 1);
    const started = await ask(server, id, session);
    return { jobId: started.body.job_id as string, status: started.status, assignment: (await poll).body };
  }

  const send = (server: RunningServer, jobId: string, seconds?: number) =>
    api(server, `/v1/relay/jobs/${jobId}/result`, {
      method: "POST",
      body: mp4Bytes(),
      headers: { ...bearer(TOKEN), "content-type": "audio/mp4", "x-filename": "a.m4a", ...(seconds === undefined ? {} : { "x-relay-duration": String(seconds) }) },
    });

  it("keeps the link's full length and why the run stopped, and bills only the part that was read", async () => {
    const server = await start(RELAY_ENV, relayWorker(1260));
    const account = await signUp(server);
    await setPlan(server, account, "creator", 2);
    const { jobId, assignment } = await handOff(server, "relay1", account);
    expect(assignment.max_seconds).toBe(1200);
    expect((await send(server, jobId, LONG)).status).toBe(202);
    const done = await read(server, jobId, account);
    expect(done.body.transcription).toMatchObject({
      metadata: { platform: "public", duration_seconds: LONG },
      credits_charged: 2,
      partial: { transcribed_seconds: 1200, total_seconds: LONG, limited_by: "credits", can_continue: false },
    });
  });

  it("keeps the measured length when the relay names a shorter one, and a full length of more than a day", async () => {
    const server = await start(RELAY_ENV, relayWorker(3000));
    const shorter = await handOff(server, "relay2");
    await send(server, shorter.jobId, 100);
    expect((await read(server, shorter.jobId)).body.transcription.partial.total_seconds).toBe(3000);
    const day = await handOff(server, "relay3");
    await send(server, day.jobId, 100_000);
    expect((await read(server, day.jobId)).body.transcription.partial.total_seconds).toBe(100_000);
  });

  it("does not bill a declared length over the limit when the whole file was read", async () => {
    const unknown = await start(RELAY_ENV, relayWorker(null));
    const first = await handOff(unknown, "relay4");
    await send(unknown, first.jobId, LONG);
    const done = await read(unknown, first.jobId);
    expect(done.body.transcription).toMatchObject({ credits_charged: 1, partial: null, metadata: { duration_seconds: null } });
    // A declared length inside the limit still fills the gap.
    const second = await handOff(unknown, "relay5");
    await send(unknown, second.jobId, 90);
    expect((await read(unknown, second.jobId)).body.transcription.metadata.duration_seconds).toBe(90);
  });

  it("restores the partial when an older relay answers too_long or no relay result arrives", async () => {
    const state = { blocked: false };
    const server = await start({ ...RELAY_ENV, RELAY_CLAIM_TIMEOUT_SECONDS: "1" }, relayWorker(1260, state));
    const account = await signUp(server);
    const first = await ask(server, "relay6", account);
    expect(first.body.transcription.partial.transcribed_seconds).toBe(600);
    await setPlan(server, account, "creator", 50);
    state.blocked = true;

    const { jobId, status } = await handOff(server, "relay6", account);
    expect(jobId).toBe(first.body.job_id);
    expect(status).toBe(202);
    expect((await api(server, `/v1/relay/jobs/${jobId}/fail`, { method: "POST", headers: bearer(TOKEN), json: { code: "too_long", reason: "duration" } })).status).toBe(200);
    const back = await read(server, jobId, account);
    expect(back.body.transcription).toMatchObject({ credits_charged: 1, partial: { transcribed_seconds: 600, can_continue: true } });
    expect(await remaining(server, account)).toBe(50);

    // Handed over but never claimed: the same ending.
    expect((await ask(server, "relay6", account)).status).toBe(202);
    await delay(1100, undefined);
    await runMaintenance(server.ctx);
    expect((await read(server, jobId, account)).body.transcription.partial.transcribed_seconds).toBe(600);
  });

  it.each([
    ["the same length", LONG, true],
    ["another length", LONG - 30, false],
    ["no length", undefined, false],
  ])("goes on from the partial after the relay only when the link still has its length: %s", async (_name, seconds, goesOn) => {
    const state = { blocked: false };
    const worker = relayWorker(3000, state);
    const server = await start(RELAY_ENV, worker);
    const account = await signUp(server);
    await ask(server, "relay8", account);
    await setPlan(server, account, "creator", 50);
    state.blocked = true;
    const { jobId } = await handOff(server, "relay8", account);
    await send(server, jobId, seconds);
    await read(server, jobId, account);
    const last = worker.requests.at(-1);
    expect(last?.target.kind).toBe("file");
    expect(last?.previous?.transcribed_seconds).toBe(goesOn ? 600 : undefined);
  });

  it("charges a continued relay run only for the difference", async () => {
    const state = { blocked: false };
    const server = await start(RELAY_ENV, relayWorker(3000, state));
    const account = await signUp(server);
    await ask(server, "relay7", account);
    await setPlan(server, account, "creator", 50);
    state.blocked = true;
    const { jobId } = await handOff(server, "relay7", account);
    await send(server, jobId, 3000);
    expect((await read(server, jobId, account)).body.transcription).toMatchObject({ credits_charged: 5, partial: null });
    await eventually(async () => (await remaining(server, account)) === 46);
  });

  it("does not blame the plan's length when an older relay refused a run that credits had shortened", async () => {
    const server = await start(RELAY_ENV, relayWorker(1260));
    const account = await signUp(server);
    await setPlan(server, account, "creator", 1);
    const { jobId } = await handOff(server, "relay8", account);
    await api(server, `/v1/relay/jobs/${jobId}/fail`, { method: "POST", headers: bearer(TOKEN), json: { code: "too_long", reason: "duration" } });
    const failed = await read(server, jobId, account);
    expect(failed.body.error.code).toBe("blocked_bot_check");
    expect(failed.body.error.upload_url).toBeDefined();
  });
});

describe("partial transcripts through MCP", () => {
  it("adds a note to the text of both tools and leaves structured content as it was", async () => {
    const session = await openSession({}, new FakeWorker(recordingOf(LONG)));
    try {
      const first = await call(session, "transcribe_video", { url: sampleUrl("mcp1") });
      const later = await call(session, "get_transcription", { job_id: first.output.job_id });
      for (const result of [first, later]) {
        const text = (result.content[0] as { text: string }).text;
        expect(text.startsWith("first 600\n\n---\nNote: ")).toBe(true);
        expect(text).toContain("the first 10:00 of 2:14:03");
        expect(Object.keys(result.output)).not.toContain("partial");
        expect(JSON.stringify(result.output)).not.toMatch(/transcribed_seconds|limited_by|limit_seconds|can_continue/);
        expect(toolOutputSchema.strict().parse(result.output)).toEqual(result.output);
        expect(result.output).toMatchObject({ status: "completed", source: { duration_seconds: LONG }, credits_charged: 1 });
      }
    } finally {
      await session.close();
    }
  });

  it("adds nothing to a complete transcript", async () => {
    const session = await openSession({}, new FakeWorker(recordingOf(300)));
    try {
      const done = await call(session, "transcribe_video", { url: sampleUrl("mcp2") });
      expect(done.content[0]).toEqual({ type: "text", text: "[00:00] Hello there" });
    } finally {
      await session.close();
    }
  });
});
