import { describe, expect, it } from "vitest";

import { partialOf, reachesFurther } from "../../src/jobs/partial.js";
import { billableSeconds, runLimit } from "../../src/quota/run-limit.js";
import { partialFixture, transcriptFixture } from "../helpers/fixtures.js";

describe("runLimit", () => {
  it("is the length limit while the credits cover it, and names length on a tie", () => {
    expect(runLimit(3600, 400)).toEqual({ maxSeconds: 3600, limitedBy: "length" });
    expect(runLimit(3600, 6)).toEqual({ maxSeconds: 3600, limitedBy: "length" });
  });

  it("is what the credits cover when that is shorter", () => {
    expect(runLimit(3600, 3)).toEqual({ maxSeconds: 1800, limitedBy: "credits" });
  });

  it("ignores credits for an account without a credit limit", () => {
    expect(runLimit(10_800, null)).toEqual({ maxSeconds: 10_800, limitedBy: "length" });
  });
});

describe("billableSeconds", () => {
  it("bills the transcribed part of a partial and the whole of a complete recording", () => {
    expect(billableSeconds(partialFixture(600, 8043), 600)).toBe(600);
    expect(billableSeconds(partialFixture(400, 3000), 600)).toBe(400);
    expect(billableSeconds(transcriptFixture(1500), 3600)).toBe(1500);
  });

  it("bills a complete transcript of unknown length by its last line, up to the limit", () => {
    const unknown = transcriptFixture();
    const upTo = (end: number) => ({ ...unknown, source: { platform: "public" }, segments: [{ start: 0, end, text: "line" }] });
    expect(billableSeconds(upTo(1500), 3600)).toBe(1500);
    expect(billableSeconds(upTo(3601), 3600)).toBe(3600);
  });

  it("never bills past the limit for a file that is a rounding error longer", () => {
    expect(billableSeconds(transcriptFixture(600.6), 600)).toBe(600);
    expect(billableSeconds(partialFixture(601, 8043), 600)).toBe(600);
  });
});

describe("partialOf", () => {
  it("is null for a complete transcript, including one stored before the key existed", () => {
    expect(partialOf(transcriptFixture())).toBeNull();
    expect(partialOf({ ...transcriptFixture(), transcribed_seconds: null })).toBeNull();
  });

  it("names the covered part, the full length and the reason", () => {
    expect(partialOf({ ...partialFixture(600, 8043), limited_by: "credits" })).toEqual({ transcribed_seconds: 600, total_seconds: 8043, limited_by: "credits" });
    expect(partialOf(partialFixture(600, null))).toEqual({ transcribed_seconds: 600, total_seconds: null, limited_by: "length" });
    // A full length that is not longer than what was heard cannot be right.
    expect(partialOf(partialFixture(600, 500))?.total_seconds).toBeNull();
  });
});

describe("reachesFurther", () => {
  it("needs more than a second beyond what is stored", () => {
    expect(reachesFurther(partialFixture(600, 8043), 601)).toBe(false);
    expect(reachesFurther(partialFixture(600, 8043), 1200)).toBe(true);
    expect(reachesFurther(partialFixture(600, null), 1200)).toBe(true);
    expect(reachesFurther(transcriptFixture(), 1200)).toBe(false);
  });

  it("stops at the end of the recording", () => {
    expect(reachesFurther(partialFixture(600, 600.5), 3600)).toBe(false);
  });

  it("is false when the earlier run already heard the audio end before its limit", () => {
    expect(reachesFurther({ ...partialFixture(400, 3000), limit_seconds: 600 }, 600)).toBe(false);
    expect(reachesFurther({ ...partialFixture(400, 3000), limit_seconds: 600 }, 3600)).toBe(false);
  });
});
