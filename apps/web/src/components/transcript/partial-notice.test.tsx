// @vitest-environment jsdom
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { PartialCoverage, Transcription } from "../../lib/api/types";

import { PartialNotice } from "./partial-notice";
import { TranscriptView } from "./transcript-view";

const partial: PartialCoverage = { transcribed_seconds: 600, total_seconds: 8043, limited_by: "length", can_continue: false };

function transcript(changes: Partial<PartialCoverage> = {}, platform = "public"): Transcription {
  const coverage = { ...partial, ...changes };
  return {
    metadata: { platform, content_type: "video", title: "Long talk", author: null, duration_seconds: coverage.total_seconds },
    language: "en",
    method: "asr",
    transcript_text: "",
    segments: [{ start: 590, end: 604, speaker: null, text: "Last line." }],
    uncertain_spans: [],
    on_screen_references: [],
    credits_charged: 1,
    partial: coverage,
  };
}

function notice(changes: Partial<PartialCoverage> = {}, options: { platform?: string; onContinue?: () => void; problem?: string } = {}) {
  render(
    <PartialNotice
      transcription={transcript(changes, options.platform)}
      onContinue={options.onContinue ?? null}
      problem={options.problem ?? null}
    />,
  );
  return screen.getByRole("region", { name: /^This transcript covers the first / });
}

describe("PartialNotice", () => {
  it("says how far the transcript goes and that a length limit applied, not what this reader's plan allows", () => {
    const region = notice();
    expect(screen.getByRole("heading", { level: 2, name: "This transcript covers the first 10:00 of 2:14:03." })).toBeTruthy();
    expect(region.textContent).toContain("A length limit applied when it was made.");
    expect(region.textContent).not.toMatch(/this plan|longest/);
    expect(screen.getByRole("link", { name: "See plans and limits" }).getAttribute("href")).toBe("/plans");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("says so when the credits ended it", () => {
    expect(notice({ limited_by: "credits" }).textContent).toContain("It goes as far as the credits allowed when it was made.");
    expect(screen.getByRole("link", { name: "See plans and limits" })).toBeTruthy();
  });

  it("says when sending the link again can help, and only then", () => {
    const hint = "If your plan or credits have changed since then, send the link again.";
    for (const limited_by of ["length", "credits"] as const) {
      expect(notice({ limited_by }).textContent).toContain(hint);
      document.body.innerHTML = "";
    }
    expect(notice({ can_continue: true }, { onContinue: () => undefined }).textContent).not.toContain("send the link again");
    document.body.innerHTML = "";
    expect(notice({}, { platform: "upload" }).textContent).not.toContain("link");
  });

  it("does not invent a full length", () => {
    notice({ total_seconds: null });
    expect(screen.getByRole("heading", { name: "This transcript covers the first 10:00 of a longer recording." })).toBeTruthy();
  });

  it("offers to continue when that would give more, for either limit", () => {
    for (const limited_by of ["length", "credits"] as const) {
      const onContinue = vi.fn();
      const region = notice({ can_continue: true, limited_by }, { onContinue });
      expect(region.textContent).toContain("Only the part that is added uses credits.");
      expect(screen.queryByRole("link")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Continue this transcript" }));
      expect(onContinue).toHaveBeenCalledOnce();
      document.body.innerHTML = "";
    }
  });

  it("tells a person with an uploaded file to upload it again", () => {
    const region = notice({}, { platform: "upload" });
    expect(region.textContent).toContain("An uploaded file can't be continued");
    expect(region.textContent).toContain("upload it again");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("shows why continuing did not work", () => {
    notice({ can_continue: true }, { onContinue: () => undefined, problem: "Too many requests." });
    expect(screen.getByRole("alert").textContent).toBe("Too many requests.");
    expect(screen.getByRole("button", { name: "Continue this transcript" })).toBeTruthy();
  });

  it("uses no pressure and no price", () => {
    for (const limited_by of ["length", "credits"] as const) {
      expect(notice({ limited_by }).textContent).not.toMatch(/\$|upgrade|hurry|only today|save|unlock|expire/i);
      document.body.innerHTML = "";
    }
  });
});

describe("partial transcript view", () => {
  it("marks the end after the last line", () => {
    const { container } = render(<TranscriptView transcription={transcript()} />);
    const end = container.querySelector(".transcript-end");
    expect(end?.textContent).toBe("This transcript ends at 10:00. The recording goes on to 2:14:03.");
    expect(end?.previousElementSibling?.classList.contains("segments")).toBe(true);
  });

  it("does not present the end of a partial transcript as the recording's length", () => {
    const { container } = render(<TranscriptView transcription={transcript({ total_seconds: null })} />);
    expect(container.querySelector(".meta-line")?.textContent).toBe("Public video · Video · English · Speech recognition");
    expect(container.querySelector(".transcript-end")?.textContent).toBe("This transcript ends at 10:00. The recording goes on.");
  });

  it("adds nothing to a whole transcript", () => {
    const whole = transcript();
    delete whole.partial;
    const { container } = render(<TranscriptView transcription={whole} />);
    expect(container.querySelector(".transcript-end")).toBeNull();
  });
});
