import { randomUUID } from "node:crypto";

import { describe, expect, it } from "vitest";

import { STORE_MODES } from "../helpers/postgres.js";
import { api, GOOD_PASSWORD } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";

const TOKEN = "attribution-test-token";
const DAY = 86_400_000;

function utcDay(offset: number): string {
  return new Date(Date.now() + offset * DAY).toISOString().slice(0, 10);
}

describe.each(STORE_MODES)("sign-ups and first transcripts per campaign on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("counts an account once, under the tags of its sign-up, and returns numbers only", async () => {
    const server = await start({ ATTRIBUTION_ADMIN_TOKEN: TOKEN });
    const signUpWith = async (campaign: string | null): Promise<{ id: string; email: string }> => {
      const email = `first-${randomUUID()}@example.test`;
      const tags = campaign === null ? {} : { last_utm_source: "tiktok", last_utm_medium: "social", last_utm_campaign: campaign };
      const result = await api(server, "/v1/auth/signup", { method: "POST", json: { email, password: GOOD_PASSWORD, ...tags } });
      expect(result.status).toBe(201);
      const user = await server.ctx.stores.users.findByEmail(email);
      if (user === undefined) throw new Error("account missing");
      return { id: user.id, email };
    };
    const charge = async (userId: string, charged: number): Promise<void> => {
      const runKey = randomUUID();
      const run = { userId, jobId: `job_${runKey}`, runKey, period: utcDay(0).slice(0, 7), now: Date.now() };
      expect((await server.ctx.stores.ledger.reserve({ ...run, credits: 1, allowance: 20 })).ok).toBe(true);
      await server.ctx.stores.ledger.settle({ ...run, reserved: 1, charged });
    };

    const reader = await signUpWith("week3");
    await signUpWith("week3");
    const failed = await signUpWith("week4");
    const untagged = await signUpWith(null);
    await charge(reader.id, 1);
    await charge(reader.id, 1);
    await charge(failed.id, 0);
    await charge(untagged.id, 1);

    const path = `/v1/admin/attribution/conversions?start_date=${utcDay(0)}&end_date=${utcDay(1)}`;
    const report = await api(server, path, { headers: { authorization: `Bearer ${TOKEN}` } });
    expect(report.status).toBe(200);
    const rows = report.body.conversions as ReadonlyArray<Record<string, unknown>>;
    const row = (campaign: string | null) => rows.find((item) => item["utm_campaign"] === campaign);
    expect(row("week3")).toMatchObject({ utm_source: "tiktok", signup_count: 2, first_transcript_count: 1, purchase_count: 0 });
    expect(row("week4")).toMatchObject({ signup_count: 1, first_transcript_count: 0 });
    expect(row(null)).toMatchObject({ utm_source: null, signup_count: 1, first_transcript_count: 1 });
    expect(report.text).not.toContain(reader.id);
    expect(report.text).not.toContain(reader.email);

    const later = `/v1/admin/attribution/conversions?start_date=${utcDay(1)}&end_date=${utcDay(2)}`;
    const empty = await api(server, later, { headers: { authorization: `Bearer ${TOKEN}` } });
    expect(empty.body.conversions).toEqual([]);
  });
});
