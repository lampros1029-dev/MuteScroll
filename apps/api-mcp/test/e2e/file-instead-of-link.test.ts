import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import type { CallToolResult } from "@modelcontextprotocol/sdk/types.js";
import { request } from "node:http";

import { describe, expect, it, vi } from "vitest";

import { periodKey } from "../../src/billing/period.js";
import { planDefinition } from "../../src/billing/plans.js";
import { toolOutputSchema, type ToolOutput } from "../../src/mcp/schemas.js";
import { delay, FakeWorker } from "../helpers/fake-worker.js";
import { audioBytes, transcriptFixture } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, createKey, sessionHeaders, signUp } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

type Called = CallToolResult & { output: ToolOutput };

async function withClient<T>(server: RunningServer, run: (tool: (name: string, args: Record<string, unknown>) => Promise<Called>) => Promise<T>, key?: string): Promise<T> {
  const client = new Client({ name: "mutescroll-file-test", version: "0.0.0" });
  const requestInit = key === undefined ? {} : { headers: { authorization: `Bearer ${key}` } };
  await client.connect(new StreamableHTTPClientTransport(new URL(`${server.baseUrl}/mcp`), { requestInit }));
  try {
    return await run(async (name, args) => {
      const result = await client.callTool({ name, arguments: args });
      return Object.assign(result as CallToolResult, { output: result.structuredContent as ToolOutput });
    });
  } finally {
    await client.close();
  }
}

function audioWorker(): FakeWorker {
  const fixture = transcriptFixture();
  return new FakeWorker(async () => ({ ...fixture, source: { ...fixture.source, platform: "upload", content_type: "audio" } }));
}

function post(url: string, fileName: string, type: string, headers: Record<string, string> = {}): Promise<Response> {
  return fetch(url, { method: "POST", headers: { ...headers, "content-type": type, "x-filename": encodeURIComponent(fileName) }, body: new Uint8Array(audioBytes("note.ogg")) });
}

describe.each(STORE_MODES)("transcribe_video given a file on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("answers with a job_id and an upload link, and get_transcription returns the uploaded audio's text", async () => {
    const worker = audioWorker();
    const server = await start({}, worker);
    await withClient(server, async (tool) => {
      const first = await tool("transcribe_video", { url: "sandbox:/mnt/data/private name.ogg", language: "el" });
      expect(first.isError).toBe(true);
      expect(() => toolOutputSchema.strict().parse(first.output)).not.toThrow();
      expect(first.output).toMatchObject({ status: "failed", job_id: expect.stringMatching(/^job_/), error: { code: "upload_required" } });
      expect(Object.keys(first.output).sort()).toEqual(["error", "job_id", "status"]);
      const jobId = first.output.job_id ?? "";
      const uploadUrl = first.output.error?.upload_url ?? "";
      expect(uploadUrl).toContain(`${server.baseUrl}/upload/`);
      expect(JSON.stringify(first)).not.toContain("private name");
      const text = (first.content[0] as { text: string }).text;
      expect(text).toContain(`Upload link: ${uploadUrl}`);
      expect(text).toContain(`call get_transcription with job_id "${jobId}"`);
      expect(text).not.toMatch(/\bprice|discount|promo|upgrade|\/pricing|\/checkout/i);

      // Nothing ran, nothing is held, and the outcome report has no failed job.
      expect(worker.requests).toHaveLength(0);
      expect(server.ctx.quota.remaining("127.0.0.1")).toBe(5);
      expect(await server.ctx.stores.jobOutcomes.listSince("2000-01-01")).toEqual([]);

      // A status check before the upload keeps the page the person already opened working.
      const waiting = await tool("get_transcription", { job_id: jobId });
      expect(waiting.output).toEqual(first.output);

      expect((await post(uploadUrl, "private name.ogg", "audio/ogg")).status).toBe(202);
      let done = await tool("get_transcription", { job_id: jobId });
      for (let i = 0; i < 100 && done.output.status !== "completed"; i += 1) {
        await delay(10, undefined);
        done = await tool("get_transcription", { job_id: jobId });
      }
      expect(done.output).toMatchObject({ status: "completed", job_id: jobId, credits_charged: 1, source: { platform: "upload", content_type: "audio" } });
      expect(worker.requests).toMatchObject([{ target: { kind: "file" }, language: "el" }]);
      expect((await post(uploadUrl, "again.ogg", "audio/ogg")).status).toBe(410);
      for (let i = 0; i < 100 && (await server.ctx.stores.jobOutcomes.listSince("2000-01-01")).length === 0; i += 1) await delay(10, undefined);
      expect(await server.ctx.stores.jobOutcomes.listSince("2000-01-01")).toMatchObject([{ outcome: "succeeded", count: 1 }]);
    });
  });

  it("gives an account its own job, hidden from everyone else and charged to the account", async () => {
    const server = await start({}, audioWorker());
    const account = await signUp(server);
    const key = await createKey(server, account);
    const asked = await withClient(server, (tool) => tool("transcribe_video", { url: "memo.m4a" }), key.key);
    const jobId = asked.output.job_id ?? "";
    const hidden = await withClient(server, (tool) => tool("get_transcription", { job_id: jobId }));
    expect(hidden.output.error?.code).toBe("not_found");

    // REST answers with a code it already has.
    const viaRest = await api(server, `/v1/transcriptions/${jobId}`, { headers: sessionHeaders(account) });
    expect(viaRest.body).toMatchObject({ status: "failed", error: { code: "invalid_url", upload_url: asked.output.error?.upload_url } });

    const before = (await api(server, "/v1/me", { headers: { cookie: account.cookie } })).body.credits.remaining;
    expect((await post(asked.output.error?.upload_url ?? "", "memo.ogg", "application/ogg")).status).toBe(202);
    let remaining = before;
    for (let i = 0; i < 200 && remaining !== before - 1; i += 1) {
      await delay(10, undefined);
      remaining = (await api(server, "/v1/me", { headers: { cookie: account.cookie } })).body.credits.remaining;
    }
    expect(remaining).toBe(before - 1);
  });

  it("gives the upload link when the host sends only a placeholder for the attachment", async () => {
    const server = await start();
    const { output } = await withClient(server, (tool) => tool("transcribe_video", { url: "chat_upload" }));
    expect(output).toMatchObject({ status: "failed", job_id: expect.stringMatching(/^job_/), error: { code: "upload_required" } });
    expect(output.error?.upload_url).toContain(`${server.baseUrl}/upload/`);
  });

  it("applies the rate limit before it creates a job", async () => {
    const server = await start({ ANON_REQUESTS_PER_MINUTE: "2" });
    await withClient(server, async (tool) => {
      await tool("transcribe_video", { url: "a.ogg" });
      await tool("transcribe_video", { url: "b.ogg" });
      const limited = await tool("transcribe_video", { url: "c.ogg" });
      expect(limited.output.error).toMatchObject({ code: "rate_limited" });
      expect(limited.output.job_id).toBeUndefined();
    });
    const facts = await server.ctx.stores.jobs.listClientFacts();
    expect(facts.reduce((total, fact) => total + fact.count, 0)).toBe(2);
  });

  it("tells an account at once when it has no credits for the upload, without creating a job", async () => {
    const server = await start({}, audioWorker());
    const account = await signUp(server);
    const key = await createKey(server, account);
    const user = await server.ctx.stores.users.findByEmail(account.email);
    if (user === undefined) throw new Error("account missing");
    const now = server.ctx.now();
    const credits = planDefinition(user.plan).monthlyCredits;
    await server.ctx.stores.ledger.reserve({ userId: user.id, jobId: "spent", runKey: "spent", period: periodKey(now), credits, allowance: credits, now });
    const result = await withClient(server, (tool) => tool("transcribe_video", { url: "a.ogg" }), key.key);
    expect(result.output.error).toMatchObject({ code: "quota_exceeded", resets_at: expect.any(String) });
    expect(result.output.error?.upload_url).toBeUndefined();
    expect(await server.ctx.stores.jobs.listClientFacts()).toEqual([]);
  });

  it("gives an anonymous caller the link even when its own address has no credits, because the uploader pays", async () => {
    const server = await start({ TRUST_PROXY: "true", ANON_CREDITS: "1" }, audioWorker());
    expect(server.ctx.quota.tryReserve("127.0.0.1")).toBe(true); // the chat's shared address
    const asked = await withClient(server, (tool) => tool("transcribe_video", { url: "a.ogg" }));
    const uploadUrl = asked.output.error?.upload_url ?? "";
    expect(asked.output.error?.code).toBe("upload_required");
    const fromChat = await post(uploadUrl, "a.ogg", "audio/ogg");
    expect(fromChat.status).toBe(429); // that address still cannot pay
    expect((await post(uploadUrl, "a.ogg", "audio/ogg", { "x-forwarded-for": "198.51.100.7" })).status).toBe(202);
  });

  it("lets the same link be used again after a fault on our side, and gives the held credit back", async () => {
    const server = await start({}, audioWorker());
    await withClient(server, async (tool) => {
      const asked = await tool("transcribe_video", { url: "a.ogg" });
      const uploadUrl = asked.output.error?.upload_url ?? "";
      vi.spyOn(server.ctx.stores.jobs, "requeueFailed").mockRejectedValueOnce(new Error("database went away"));
      expect((await post(uploadUrl, "a.ogg", "audio/ogg")).status).toBe(500);
      expect(server.ctx.quota.remaining("127.0.0.1")).toBe(5);
      const again = await tool("get_transcription", { job_id: asked.output.job_id ?? "" });
      expect(again.output.error?.upload_url).toBe(uploadUrl);
      expect((await post(uploadUrl, "a.ogg", "audio/ogg")).status).toBe(202);
    });
  });

  it("gives another link while an upload is stalled, and that one works", async () => {
    const server = await start({}, audioWorker());
    await withClient(server, async (tool) => {
      const asked = await tool("transcribe_video", { url: "a.ogg" });
      const uploadUrl = asked.output.error?.upload_url ?? "";
      const stalled = request(uploadUrl, { method: "POST", headers: { "content-type": "audio/ogg", "x-filename": "a.ogg", "content-length": "5000" } });
      stalled.on("error", () => undefined);
      stalled.write(audioBytes("note.ogg"));
      try {
        const token = uploadUrl.split("/").at(-1) ?? "";
        await vi.waitFor(() => expect(server.ctx.uploads.peek(token)).toBe("leased"));
        expect((await post(uploadUrl, "a.ogg", "audio/ogg")).status).toBe(409);
        const again = await tool("get_transcription", { job_id: asked.output.job_id ?? "" });
        const freshUrl = again.output.error?.upload_url ?? "";
        expect(freshUrl).not.toBe(uploadUrl);
        expect((await post(freshUrl, "a.ogg", "audio/ogg")).status).toBe(202);
        expect((await post(uploadUrl, "a.ogg", "audio/ogg")).status).toBe(410);
      } finally {
        stalled.destroy();
      }
    });
  });

  it.each([
    ["http://127.0.0.1/a.ogg", "unsafe_url"],
    ["http://localhost/a.ogg", "unsafe_url"],
    ["https://user:pass@example.com/a.ogg", "unsafe_url"],
    ["https://example.com:8443/a.ogg", "unsafe_url"],
    ["ftp://example.com/a.ogg", "unsafe_url"],
    ["example.com/a.ogg", "invalid_url"],
    ["not a link", "invalid_url"],
  ])("still refuses %s without a job or an upload link", async (url, code) => {
    const server = await start();
    const result = await withClient(server, (tool) => tool("transcribe_video", { url }));
    expect(result.output.error?.code).toBe(code);
    expect(result.output.error?.upload_url).toBeUndefined();
    expect(result.output.job_id).toBeUndefined();
    expect(await server.ctx.stores.jobs.listClientFacts()).toEqual([]);
  });

  it("keeps the REST answer for a file where the link goes", async () => {
    const server = await start();
    for (const [url, code] of [["memo.m4a", "invalid_url"], ["file:///home/me/memo.m4a", "unsafe_url"]] as const) {
      const result = await api(server, "/v1/transcriptions", { method: "POST", json: { url } });
      expect(result.status).toBe(400);
      expect(result.body.error).toMatchObject({ code });
      expect(result.body.error.upload_url).toBeUndefined();
    }
    expect(await server.ctx.stores.jobs.listClientFacts()).toEqual([]);
  });
});
