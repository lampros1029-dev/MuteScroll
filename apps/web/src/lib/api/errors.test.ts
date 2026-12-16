import { describe, expect, it } from "vitest";

import { codeFromStatus, describeFailure, isKnownErrorCode } from "./errors";

describe("describeFailure", () => {
  it("prefers the API message and keeps our next step", () => {
    const view = describeFailure({
      status: 400,
      code: "unsupported_url",
      message: "This isn't a supported video link. Paste a public video link, or upload a file.",
    });
    expect(view.title).toBe("This link isn't supported");
    expect(view.message).toContain("public video link");
    expect(view.nextStep).toContain("upload the file");
    expect(view.offerUpload).toBe(false);
  });

  it("offers an upload for retrieval failures", () => {
    const retrieval = describeFailure({ status: 502, code: "retrieval_failed", message: "" });
    expect(retrieval.offerUpload).toBe(true);
    expect(retrieval.retryable).toBe(true);
    expect(retrieval.message).toContain("The site returned no video or audio we could read.");
  });

  it("sends a chat job that waits for a file to its own upload page, and does not blame a link", () => {
    const message = "That doesn't look like a valid link. Paste the full https:// link, or upload the audio or video file.";
    const waiting = describeFailure({ status: 200, code: "invalid_url", message, uploadUrl: "https://api.example.test/upload/abc" });
    expect(waiting.title).toBe("This one is waiting for your file");
    expect(waiting.link).toEqual({ href: "https://api.example.test/upload/abc", label: "Open the upload page" });
    expect(`${waiting.message} ${waiting.nextStep}`).not.toMatch(/valid link|https:/);
    expect(waiting.offerUpload).toBe(false); // the box on the page would start another job

    expect(describeFailure({ status: 400, code: "invalid_url", message }).title).toBe("That link isn't valid");
    expect(describeFailure({ status: 400, code: "invalid_url", message, uploadUrl: "javascript:alert(1)" }).link).toBeNull();
  });

  it("points quota and length problems at the plans page", () => {
    const quota = describeFailure({ status: 429, code: "quota_exceeded", message: "Limit reached." });
    expect(quota.link).toEqual({ href: "/plans", label: "See plans and limits" });
    expect(quota.offerUpload).toBe(false);
    expect(describeFailure({ status: 413, code: "too_long", message: "" }).link?.href).toBe("/plans");
  });

  it("gives a blocked link, a failed fetch and an access wall different reasons, in the site's own words", () => {
    const codes = ["blocked_bot_check", "retrieval_failed", "private_or_login_required", "unavailable", "drm_protected", "asr_error"];
    const views = codes.map((code) =>
      describeFailure({ status: 502, code, message: "Reason: the API wording, written for an assistant. Nothing was charged. Use the one-time upload path." }),
    );
    expect(new Set(views.map((view) => view.message)).size).toBe(codes.length);
    expect(new Set(views.map((view) => view.title)).size).toBe(codes.length);
    for (const view of views) {
      const text = `${view.title} ${view.message} ${view.nextStep}`;
      expect(text).not.toMatch(/Reason:|the API wording/);
      expect(text).not.toMatch(/any public video link|youtube|tiktok|instagram|facebook|cookie/i);
    }
    expect(views[0]?.message).toContain("automated-access check");
    expect(views[0]?.message).toContain("not a problem with your account");
    expect(views[0]?.nextStep).toContain("does not sign in or bypass");
    expect(views[2]?.nextStep).toContain("does not sign in or bypass access controls");
    expect(views[5]?.message).toContain("speech-recognition step failed");
  });

  it("says what happened on an internal failure, without the assistant prefix or a repeated next step", () => {
    const timeout = describeFailure({
      status: 500,
      code: "internal",
      message:
        "Reason: the transcription ran out of time before it finished, which can happen with long or slow-to-fetch videos. You weren't charged for this. Try again in a few minutes, or upload a shorter file.",
    });
    expect(timeout.message).toBe("The transcription ran out of time before it finished, which can happen with long or slow-to-fetch videos.");
    expect(timeout.nextStep).toBe("Failed jobs never use credits. Try again in a few minutes.");
    expect(timeout.retryable).toBe(true);
  });

  it("states the length limit when the API supplies it", () => {
    const tenMinutes = describeFailure({ status: 413, code: "too_long", message: "Reason: anything.", limitSeconds: 600 });
    expect(tenMinutes.message).toBe("This video or audio file is longer than the 10-minute limit for one transcription. No credits were used.");
    expect(describeFailure({ status: 413, code: "too_long", message: "", limitSeconds: 3 * 3600 }).message).toContain("the 3-hour limit");
    expect(describeFailure({ status: 413, code: "too_long", message: "", limitSeconds: 5400 }).message).toContain("the 1-hour 30-minute limit");
    expect(describeFailure({ status: 413, code: "too_long", message: "" }).message).toBe(
      "This video or audio file is longer than the limit for one transcription. No credits were used.",
    );
  });

  it("does not call an uploaded audio file a video when the failure can come from either", () => {
    for (const code of ["too_long", "no_speech", "asr_error", "media_error", "not_found", "unsupported_file", "file_too_large"]) {
      const view = describeFailure({ status: 422, code, message: "" });
      expect(`${view.title} ${view.message} ${view.nextStep}`).not.toMatch(/this video(?! or audio)|the video\b/i);
    }
    expect(describeFailure({ status: 415, code: "unsupported_file", message: "" }).nextStep).toContain(
      "Audio: MP3, M4A, WAV, OGG, OPUS, FLAC, AAC, AMR. Video: MP4, MOV, WebM.",
    );
  });

  it("never offers a retry for input problems", () => {
    expect(describeFailure({ status: 400, code: "invalid_url", message: "" }).retryable).toBe(false);
  });

  it("maps unknown codes using the HTTP status", () => {
    const tooLarge = describeFailure({ status: 413, code: "something_new", message: "" });
    expect(tooLarge.title).toBe("That file is too large");
    const unsupported = describeFailure({ status: 415, code: "", message: "" });
    expect(unsupported.title).toBe("This file type isn't supported");
    const server = describeFailure({ status: 500, code: "", message: "stack trace here" });
    expect(server.title).toBe("Something went wrong on our side");
    expect(server.message).toBe("stack trace here");
  });

  it("treats a missing HTTP response as a network failure", () => {
    const view = describeFailure({ status: 0, code: "network_error", message: "" });
    expect(view.title).toBe("We couldn't reach the server");
    expect(view.retryable).toBe(true);
  });

  it("caps very long server messages and collapses whitespace", () => {
    const view = describeFailure({ status: 400, code: "invalid_url", message: `  a\n\n${"b".repeat(600)}  ` });
    expect(view.message.length).toBeLessThanOrEqual(400);
    expect(view.message.startsWith("a b")).toBe(true);
  });
});

describe("error code helpers", () => {
  it("recognises known codes only", () => {
    expect(isKnownErrorCode("quota_exceeded")).toBe(true);
    expect(isKnownErrorCode("worker_timeout")).toBe(false);
  });

  it("maps statuses to codes", () => {
    expect(codeFromStatus(0)).toBe("network_error");
    expect(codeFromStatus(402)).toBe("payment_required");
    expect(codeFromStatus(503)).toBe("server_error");
    expect(codeFromStatus(200)).toBe("internal");
  });
});
