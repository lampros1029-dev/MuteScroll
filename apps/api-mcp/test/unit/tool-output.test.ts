import { describe, expect, it } from "vitest";

import { partialNote } from "../../src/mcp/messages.js";
import { LONG_TRANSCRIPT_WORDS, failureOutput, isLongTranscript, toCallToolResult } from "../../src/mcp/output.js";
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
      text: "Reason: an internal fault on MuteScroll's side, not a problem with the link or the file. Please try again in a few minutes. You weren't charged for this.",
    });
  });
});

describe("long transcripts", () => {
  const WEB = "https://mutescroll.xyz";
  const completed = (text: string) => ({ status: "completed" as const, job_id: JOB_ID, transcript_text: text });
  const textOf = (result: ReturnType<typeof toCallToolResult>) => (result.content[0] as { text: string }).text;

  it("leaves a short transcript as the transcript alone", () => {
    const text = "[00:00] Hello there";
    expect(textOf(toCallToolResult(completed(text), undefined, WEB))).toBe(text);
  });

  it("ends a long transcript with the full-text note and the transcript page link, text unchanged", () => {
    const text = Array.from({ length: LONG_TRANSCRIPT_WORDS }, (_, i) => `w${i}`).join(" ");
    const output = completed(text);
    const result = toCallToolResult(output, undefined, WEB);
    const shown = textOf(result);
    expect(shown.startsWith(`${text}

---
Note: this transcript is long.`)).toBe(true);
    expect(shown).toContain("canvas");
    expect(shown).toContain("file");
    expect(shown).toContain(`https://mutescroll.xyz/try?job=${JOB_ID}`);
    expect(shown).not.toMatch(/pricing|checkout|upgrade|plans/i);
    // Structured content carries the transcript only, exactly as before.
    expect(result.structuredContent).toEqual(output);
  });

  it("adds the partial note after the text, before the long note, and never to structured content", () => {
    const note = partialNote({ transcribed_seconds: 600, total_seconds: 8043, limited_by: "length" }, PLANS);
    const short = completed("[00:00] Hello there");
    const result = toCallToolResult(short, undefined, WEB, note);
    expect(textOf(result)).toBe(`[00:00] Hello there\n\n---\n${note}`);
    expect(result.structuredContent).toEqual(short);

    const long = completed(Array.from({ length: LONG_TRANSCRIPT_WORDS }, () => "word").join(" "));
    const shown = textOf(toCallToolResult(long, undefined, WEB, note));
    expect(shown.startsWith(`${long.transcript_text}\n\n---\n${note}\nNote: this transcript is long.`)).toBe(true);
    // The page holds the same part, so it must not be called the full transcript.
    expect(shown).toContain(`This transcript, with exports, is also here: ${WEB}/try?job=${JOB_ID}`);
    expect(shown).not.toContain("full transcript");
    expect(textOf(toCallToolResult(long, undefined, WEB))).toContain(` The full transcript, with exports, is also here: ${WEB}/try?job=${JOB_ID}`);
  });

  it("words the partial note plainly: how far, why, and that the person must be told", () => {
    const length = partialNote({ transcribed_seconds: 600, total_seconds: 8043, limited_by: "length" }, PLANS);
    expect(length).toContain("the first 10:00 of 2:14:03");
    expect(length).toContain("not the whole recording");
    expect(length).toMatch(/tell the person/i);
    expect(length).toContain(`Plan details: ${PLANS}`);
    const credits = partialNote({ transcribed_seconds: 1800, total_seconds: null, limited_by: "credits" }, PLANS);
    expect(credits).toContain("the first 30:00 of");
    expect(credits).toContain("credits");
    expect(credits).not.toBe(length);
    for (const note of [length, credits]) expect(note).not.toMatch(/checkout|pricing|upgrade|discount|trial|\bprices?\b|\bsave\b|\bbuy\b|any video/i);
  });

  it("counts characters for text written without spaces", () => {
    expect(isLongTranscript("字".repeat(6000))).toBe(true);
    expect(isLongTranscript("字".repeat(500))).toBe(false);
    expect(isLongTranscript(Array.from({ length: LONG_TRANSCRIPT_WORDS - 1 }, () => "a").join(" "))).toBe(false);
  });

  it("adds nothing when no website origin is given", () => {
    const text = Array.from({ length: LONG_TRANSCRIPT_WORDS }, () => "word").join(" ");
    expect(textOf(toCallToolResult(completed(text)))).toBe(text);
  });
});
