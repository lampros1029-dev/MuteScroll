import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { afterEach, describe, expect, it } from "vitest";

import { MediaWorkerError } from "../../src/worker/errors.js";
import { delay, FakeWorker } from "../helpers/fake-worker.js";
import { sampleUrl, transcriptFixture } from "../helpers/fixtures.js";
import { startTestServer, testConfig, type RunningServer } from "../helpers/harness.js";
import { api, bearer } from "../helpers/rest.js";

const ADMIN_TOKEN = "admin-stats-token-1";
const DEC_22 = Date.UTC(2026, 11, 22, 12);
const CHATGPT = { "user-agent": "openai-mcp/1.0.0" };
const PRIVATE = "private-name";

describe("failed MCP calls in GET /v1/admin/job-outcomes", () => {
  let server: RunningServer;
  let client: Client | undefined;

  afterEach(async () => {
    await client?.close();
    client = undefined;
    await server.close();
  });

  async function start(worker = new FakeWorker()): Promise<Client> {
    server = await startTestServer(testConfig({ ADMIN_STATS_TOKEN: ADMIN_TOKEN }), { worker, now: () => DEC_22 });
    client = new Client({ name: "host", version: "1" });
    await client.connect(new StreamableHTTPClientTransport(new URL(`${server.baseUrl}/mcp`), { requestInit: { headers: CHATGPT } }));
    return client;
  }

  /** The report once `reasons` counters are there. Counting does not hold up the answer, so it can come a moment later. */
  async function report(reasons: number): Promise<{ text: string; body: { failed_calls: { reason: string }[]; outcomes: unknown[]; totals: unknown[] } }> {
    const deadline = Date.now() + 3000;
    for (;;) {
      const answer = await api(server, "/v1/admin/job-outcomes", { headers: bearer(ADMIN_TOKEN) });
      if (answer.body.failed_calls?.length >= reasons) return answer;
      if (Date.now() > deadline) throw new Error(`not counted in time: ${answer.text}`);
      await delay(10, undefined);
    }
  }

  function post(body: string, headers: Record<string, string> = {}, signal?: AbortSignal): Promise<Response> {
    return fetch(`${server.baseUrl}/mcp`, {
      method: "POST",
      body,
      headers: { ...CHATGPT, "content-type": "application/json", accept: "application/json, text/event-stream", ...headers },
      ...(signal === undefined ? {} : { signal }),
    });
  }

  const toolCall = (url: string): string =>
    JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "transcribe_video", arguments: { url } } });

  it("counts each refused call by day, reason and client, apart from the finished jobs", async () => {
    const host = await start();
    const transcribe = (args: Record<string, unknown>) => host.callTool({ name: "transcribe_video", arguments: args });

    expect((await transcribe({ url: `${PRIVATE} holiday` })).isError).toBe(true);
    expect((await transcribe({ url: `${PRIVATE} birthday` })).isError).toBe(true);
    expect((await transcribe({ url: "chat_upload" })).isError).toBe(true);
    // The library refuses these two before the tool runs.
    expect((await transcribe({ url: `https://files.example/${PRIVATE}?sig=${"a".repeat(3000)}` })).isError).toBe(true);
    expect((await transcribe({ link: PRIVATE })).isError).toBe(true);
    expect((await host.callTool({ name: PRIVATE, arguments: {} })).isError).toBe(true);
    expect((await host.callTool({ name: "get_transcription", arguments: { job_id: PRIVATE } })).isError).toBe(true);

    const { body, text } = await report(6);
    expect(body.failed_calls).toEqual([
      { day: "2026-12-22", reason: "arguments_url_invalid_type", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "arguments_url_too_big", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "invalid_url", client: "chatgpt", count: 2 },
      { day: "2026-12-22", reason: "not_found", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "unknown_tool", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "upload_required", client: "chatgpt", count: 1 },
    ]);
    expect(body.outcomes).toEqual([]);
    expect(body.totals).toEqual([]);
    expect(text).not.toContain(PRIVATE);
  });

  it("counts a call whose job failed, and not one that worked", async () => {
    const host = await start(
      new FakeWorker(async (request) => {
        if (request.target.kind === "url" && request.target.url.includes("callbad")) throw new MediaWorkerError("blocked_bot_check");
        return transcriptFixture();
      }),
    );
    expect((await host.callTool({ name: "transcribe_video", arguments: { url: sampleUrl("callgood001") } })).isError).toBe(false);
    expect((await host.callTool({ name: "transcribe_video", arguments: { url: sampleUrl("callbad0001") } })).isError).toBe(true);

    const { body } = await report(1);
    expect(body.failed_calls).toEqual([{ day: "2026-12-22", reason: "blocked_bot_check", client: "chatgpt", count: 1 }]);
    expect(body.outcomes).toHaveLength(2);
  });

  it("counts an error of our own, and what is refused before any tool", async () => {
    const host = await start();
    server.ctx.service.getVisible = () => Promise.reject(new Error(PRIVATE));
    expect((await host.callTool({ name: "get_transcription", arguments: { job_id: "job_1" } })).isError).toBe(true);

    expect((await post(toolCall(sampleUrl("callauth001")), { authorization: "Bearer mso_expired" })).status).toBe(401);
    expect((await post("{ not json")).status).toBe(400);
    expect((await post(toolCall(sampleUrl("callaccept1")), { accept: "text/plain" })).status).toBe(406);
    expect((await post(toolCall(sampleUrl("callversion")), { "mcp-protocol-version": "2999-01-01" })).status).toBe(400);
    const noObject = { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "transcribe_video", arguments: PRIVATE } };
    await (await post(JSON.stringify(noObject))).text();
    // A browser that opens the address is not a failed call.
    expect((await fetch(`${server.baseUrl}/mcp`)).status).toBe(406);

    const { body, text } = await report(6);
    expect(body.failed_calls).toEqual([
      { day: "2026-12-22", reason: "http_400", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "http_401", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "http_406", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "internal_error", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "rejected", client: "chatgpt", count: 1 },
      { day: "2026-12-22", reason: "unsupported_protocol_version", client: "chatgpt", count: 1 },
    ]);
    expect(text).not.toContain(PRIVATE);
  });

  it("counts a call the host gave up on once, whatever it ends with", async () => {
    let fail: (() => void) | undefined;
    await start(new FakeWorker(() => new Promise((_resolve, reject) => (fail = () => reject(new MediaWorkerError("retrieval_failed"))))));
    let ended: Promise<unknown> | undefined;
    const settle = server.ctx.service.waitForSettled.bind(server.ctx.service);
    server.ctx.service.waitForSettled = (...args) => {
      const waiting = settle(...args);
      ended = waiting;
      return waiting;
    };
    const host = new AbortController();
    const answer = post(toolCall(sampleUrl("callgone001")), {}, host.signal).then((response) => response.text());
    while (fail === undefined || ended === undefined) await delay(5, undefined);
    host.abort();
    await expect(answer).rejects.toThrow();

    expect((await report(1)).body.failed_calls).toMatchObject([{ reason: "disconnected", count: 1 }]);
    fail();
    expect(await ended).toMatchObject({ status: "failed" });
    await delay(50, undefined);
    expect((await report(1)).body.failed_calls).toMatchObject([{ reason: "disconnected", count: 1 }]);
  });

  it("counts a call the host gave up on before the tool started", async () => {
    await start();
    let waiting = false;
    server.ctx.stores.mcpSessions.recall = () => {
      waiting = true;
      return new Promise(() => undefined);
    };
    const host = new AbortController();
    const answer = post(toolCall(sampleUrl("callearly01")), { "mcp-session-id": "session-early-1" }, host.signal);
    while (!waiting) await delay(5, undefined);
    host.abort();
    await expect(answer).rejects.toThrow();
    expect((await report(1)).body.failed_calls).toMatchObject([{ reason: "disconnected", client: "chatgpt", count: 1 }]);
  });

  it("writes a batch of bad calls once, with its number", async () => {
    await start();
    const writes: number[] = [];
    const add = server.ctx.stores.jobOutcomes.addFailedCalls.bind(server.ctx.stores.jobOutcomes);
    server.ctx.stores.jobOutcomes.addFailedCalls = (row) => {
      writes.push(row.count);
      return add(row);
    };
    const batch = Array.from({ length: 50 }, (_value, id) => ({ jsonrpc: "2.0", id, method: "tools/call", params: { name: "nothing", arguments: {} } }));
    await (await post(JSON.stringify(batch))).text();
    await report(1);
    expect(writes).toEqual([50]);
  });

  it("writes what it still holds when the server stops", async () => {
    const host = await start();
    await host.callTool({ name: "transcribe_video", arguments: { url: "not a link" } });
    const { stores } = server.ctx;
    await client?.close();
    client = undefined;
    await server.close();
    expect(await stores.jobOutcomes.listFailedCallsSince("2026-12-01")).toMatchObject([{ reason: "invalid_url", count: 1 }]);
  });

  it("still answers when the counter cannot be written", async () => {
    const host = await start();
    server.ctx.stores.jobOutcomes.addFailedCalls = () => Promise.reject(new Error("database down"));
    const result = await host.callTool({ name: "transcribe_video", arguments: { url: "not a link" } });
    expect(result.structuredContent).toMatchObject({ error: { code: "invalid_url" } });
  });
});
