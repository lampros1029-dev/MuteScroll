import { afterEach, describe, expect, it } from "vitest";

import { MediaWorkerError } from "../../src/worker/errors.js";
import { sampleUrl, transcriptFixture } from "../helpers/fixtures.js";
import { delay, FakeWorker } from "../helpers/fake-worker.js";
import { api, bearer } from "../helpers/rest.js";
import { startTestServer, testConfig, type RunningServer } from "../helpers/harness.js";

const ADMIN_TOKEN = "admin-stats-token-1";
const DAY_MS = 24 * 60 * 60 * 1000;
const DEC_8 = Date.UTC(2026, 11, 8, 12);

describe("GET /v1/admin/job-outcomes", () => {
  let server: RunningServer;

  afterEach(async () => {
    await server.close();
  });

  it("counts outcomes by day, code and client, and keeps them after the jobs are pruned", async () => {
    let clock = DEC_8;
    const worker = new FakeWorker(async (request) => {
      if (request.target.kind === "url" && request.target.url.includes("outcomebad")) throw new MediaWorkerError("blocked_bot_check");
      return transcriptFixture();
    });
    server = await startTestServer(testConfig({ ADMIN_STATS_TOKEN: ADMIN_TOKEN, TRUST_PROXY: "true" }), { worker, now: () => clock });

    for (const [index, id] of ["outcomegood1", "outcomebad01", "outcomebad02"].entries()) {
      const started = await api(server, "/v1/transcriptions", {
        method: "POST",
        json: { url: sampleUrl(id) },
        headers: { "x-mutescroll-source": "web", "user-agent": "Mozilla/5.0", "x-forwarded-for": `203.0.113.${60 + index}` },
      });
      // A job that fails while the request is still waiting answers with its error status.
      if (id === "outcomegood1") expect(started.status).toBeLessThan(300);
      else expect(started.body.error.code).toBe("blocked_bot_check");
    }

    const deadline = Date.now() + 3000;
    let report = await api(server, "/v1/admin/job-outcomes", { headers: bearer(ADMIN_TOKEN) });
    while (report.body?.totals?.[0]?.total !== 3) {
      if (Date.now() > deadline) throw new Error("outcomes were not counted in time");
      await delay(10, undefined);
      report = await api(server, "/v1/admin/job-outcomes", { headers: bearer(ADMIN_TOKEN) });
    }
    expect(report.status).toBe(200);
    const expected = {
      outcomes: [
        { day: "2026-12-08", outcome: "blocked_bot_check", client: "web", count: 2 },
        { day: "2026-12-08", outcome: "succeeded", client: "web", count: 1 },
      ],
      totals: [{ day: "2026-12-08", total: 3, succeeded: 1, failed: 2 }],
      failed_calls: [],
    };
    expect(report.body).toEqual({ days: 14, since: "2026-11-25", ...expected });
    expect(report.text).not.toContain("203.0.113");
    expect(report.text).not.toContain("outcomebad");

    // Three days later every job row has expired and been deleted. The counters remain.
    clock = DEC_8 + 3 * DAY_MS;
    expect(await server.ctx.stores.jobs.pruneExpired()).toBe(3);
    expect(await server.ctx.stores.jobs.listClientFacts()).toEqual([]);
    const later = await api(server, "/v1/admin/job-outcomes?days=9999", { headers: bearer(ADMIN_TOKEN) });
    expect(later.body).toEqual({ days: 90, since: "2026-09-13", ...expected });

    const narrow = await api(server, "/v1/admin/job-outcomes?days=1", { headers: bearer(ADMIN_TOKEN) });
    expect(narrow.body).toEqual({ days: 1, since: "2026-12-11", outcomes: [], totals: [], failed_calls: [] });

    const malformed = await api(server, "/v1/admin/job-outcomes?days=two", { headers: bearer(ADMIN_TOKEN) });
    expect(malformed.status).toBe(400);
  });

  it("answers 401 without the right token and never echoes it", async () => {
    server = await startTestServer(testConfig({ ADMIN_STATS_TOKEN: ADMIN_TOKEN }));
    const refused = await api(server, "/v1/admin/job-outcomes", { headers: bearer("not-the-real-token") });
    expect(refused.status).toBe(401);
    expect(refused.text).not.toContain(ADMIN_TOKEN);
    expect((await api(server, "/v1/admin/job-outcomes")).status).toBe(401);
  });

  it("is hidden when the token is unset", async () => {
    server = await startTestServer(testConfig());
    const hidden = await api(server, "/v1/admin/job-outcomes", { headers: bearer(ADMIN_TOKEN) });
    expect(hidden.status).toBe(404);
  });
});
