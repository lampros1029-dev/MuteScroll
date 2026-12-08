import { describe, expect, it } from "vitest";

import { failureOutput, toCallToolResult } from "../../src/mcp/output.js";
import { toolOutputSchema } from "../../src/mcp/schemas.js";

const PLANS = "https://mutescroll.xyz/plans";
const UPLOAD = "https://api.example.test/upload/abcdefghijklmnopqrstu";
const JOB_ID = "job_11111111-1111-1111-1111-111111111111";

describe("failure reasons", () => {
  it("gives a blocked link, a failed fetch, and an access wall different reasons", () => {
    const codes = ["blocked_bot_check", "retrieval_failed", "private_or_login_required", "asr_error", "worker_timeout", "worker_failed"] as const;
    const messages = codes.map((code) => failureOutput(code, { plansUrl: PLANS }).error?.message ?? "");
    expect(new Set(messages).size).toBe(codes.length);
    for (const message of messages) expect(message).toMatch(/^Reason: /);
    expect(messages[0]).toContain("automated-access check");
    expect(messages[0]).toContain("not a problem with the account");
  });
});

describe("length limit", () => {
  it("carries limit_seconds on too_long only, and fits the output schema", () => {
    const output = failureOutput("too_long", { jobId: JOB_ID, plansUrl: PLANS, limitSeconds: 600 });
    expect(output.error?.limit_seconds).toBe(600);
    expect(output.error?.message).toContain("the 10-minute limit");
    expect(toolOutputSchema.parse(output)).toEqual(output);

    expect(failureOutput("too_long", { plansUrl: PLANS }).error).not.toHaveProperty("limit_seconds");
    expect(failureOutput("retrieval_failed", { plansUrl: PLANS, limitSeconds: 600 }).error).not.toHaveProperty("limit_seconds");
  });
});

describe("upload fallback text", () => {
  it("includes the job_id the upload completes, at the top level of structured content", () => {
    const output = failureOutput("blocked_bot_check", { jobId: JOB_ID, plansUrl: PLANS, uploadUrl: UPLOAD });
    const result = toCallToolResult(output);

    expect(toolOutputSchema.parse(result.structuredContent)).toEqual(output);
    expect(output.job_id).toBe(JOB_ID);
    expect(output.error?.upload_url).toBe(UPLOAD);
    expect(output.error).not.toHaveProperty("job_id");
    expect(result.content[0]).toEqual({
      type: "text",
      text: `${output.error?.message ?? ""} Upload link: ${UPLOAD} After the file is uploaded, call get_transcription with job_id "${JOB_ID}".`,
    });
  });

  it("leaves failures without an upload link as the message alone", () => {
    const output = failureOutput("worker_failed", { jobId: JOB_ID, plansUrl: PLANS });
    const result = toCallToolResult(output);
    expect(result.content[0]).toEqual({
      type: "text",
      text: "Reason: an internal fault on MuteScroll's side, not a problem with the link. Please try again in a few minutes. You weren't charged for this.",
    });
  });
});
