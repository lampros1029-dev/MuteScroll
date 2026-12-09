import { describe, expect, it } from "vitest";

import { sourceUrlOf } from "../../src/api/views.js";
import { completedOutput } from "../../src/mcp/output.js";
import { transcriptFixture } from "../helpers/fixtures.js";

describe("sourceUrlOf", () => {
  it("returns the public link from a URL job's key, for every scope", () => {
    for (const scope of ["anonymous", "user:usr_1", "team:usr_2"]) {
      expect(sourceUrlOf({ platform: "public", key: `${scope}|https://example.com/v?x=1|auto` })).toBe("https://example.com/v?x=1");
    }
  });

  it("returns null for uploads, unknown platforms, and anything that is not http(s)", () => {
    expect(sourceUrlOf({ platform: "upload", key: "upload|job_1" })).toBeNull();
    expect(sourceUrlOf({ platform: null, key: "anonymous|https://example.com/v|auto" })).toBeNull();
    expect(sourceUrlOf({ platform: "public", key: "anonymous|javascript:alert(1)|auto" })).toBeNull();
    expect(sourceUrlOf({ platform: "public", key: "broken" })).toBeNull();
  });
});

describe("MCP tool output", () => {
  it("does not carry the source link, so the approved tool shape is unchanged", () => {
    const job = {
      id: "job_1",
      key: "anonymous|https://example.com/v|auto",
      status: "succeeded" as const,
      language: "auto",
      platform: "public",
      ownerUserId: null,
      teamOwnerId: null,
      result: transcriptFixture(60),
      failure: null,
      creditsCharged: 1,
      createdAt: 0,
      updatedAt: 0,
      expiresAt: 0,
      client: "other" as const,
    };
    const output = completedOutput(job as never);
    expect(JSON.stringify(output)).not.toContain("source_url");
    expect(JSON.stringify(output)).not.toContain("example.com/v");
  });
});
