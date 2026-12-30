// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { handLink } from "../../lib/handed-link";

import { TryClient } from "./try-client";

const LINK = "https://example.com/video/abcdefghijk";
const REAL_JOB_ID = "job_6f1c2b9e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";

const transcription = {
  metadata: { platform: "public", content_type: "video", title: "Captions example", author: null, duration_seconds: 58 },
  language: "en",
  method: "captions",
  transcript_text: "[00:00] Hello $10 world",
  segments: [{ start: 0, end: 5, speaker: null, text: "Hello $10 world" }],
  uncertain_spans: [],
  on_screen_references: [],
  credits_charged: 1,
};

function jsonResponse(status: number, body: unknown): Response {
  return { status, text: async () => JSON.stringify(body) } as unknown as Response;
}

/** Puts the page at an address, as a link, a reload or Back would. */
function visit(params: Record<string, string> = {}): void {
  window.history.replaceState(null, "", `/try?${new URLSearchParams(params).toString()}`);
}

/** Arrives from the homepage form, which starts the link without another click. */
function visitFromForm(): void {
  handLink(LINK);
  visit({ url: LINK });
}

describe("TryClient", () => {
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    window.sessionStorage.clear();
    fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    visit();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("starts a link, polls while processing, then shows the transcript and the address of the job", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-abcdef12" }))
      .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-abcdef12" }))
      .mockResolvedValueOnce(jsonResponse(200, { status: "completed", job_id: "job-abcdef12", transcription }));

    visitFromForm();
    render(<TryClient initialUrl={LINK} pollIntervalMs={1} maxWaitMs={60_000} />);

    expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
    expect(screen.getByText("Transcript ready.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy as Markdown" })).toBeTruthy();

    const posted = fetchMock.mock.calls[0];
    expect(posted?.[0]).toBe("/api/v1/transcriptions");
    expect(JSON.parse(String((posted?.[1] as RequestInit).body))).toEqual({ url: LINK, language: "auto" });
    expect(fetchMock.mock.calls[2]?.[0]).toBe("/api/v1/transcriptions/job-abcdef12");
    expect(window.location.search).toBe(`?url=${encodeURIComponent(LINK)}&job=job-abcdef12`);
    expect(screen.getByRole("link", { name: "Download TXT" }).getAttribute("href")).toBe(
      "/api/v1/transcriptions/job-abcdef12/export?format=txt",
    );
  });

  it("shows the reason and an upload box when retrieval fails", async () => {
    fetchMock.mockResolvedValueOnce(
      jsonResponse(502, {
        error: {
          code: "retrieval_failed",
          message:
            "Reason: MuteScroll could not fetch a video from this link. The hosting site returned no readable video or audio: the link may not open a single video, the site may not be one MuteScroll can read, or the fetch failed. Nothing was charged. Check that the link opens the video itself, or use the one-time upload path.",
          upload_url: "https://api.example/upload/token",
        },
      }),
    );

    render(<TryClient />);
    fireEvent.change(screen.getByLabelText("Video link"), { target: { value: "https://example.com/video/123456789" } });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe" }));

    expect(await screen.findByRole("heading", { level: 2, name: "We couldn't fetch a video from this link" })).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("The site returned no video or audio we could read.");
    expect(screen.getByRole("alert").textContent).not.toContain("Reason:");
    expect(screen.getByRole("heading", { level: 2, name: "Upload the file instead" })).toBeTruthy();
    expect(document.querySelector('input[type="file"]')).not.toBeNull();
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
  });

  it("explains quota problems with a link to plans and no upload offer", async () => {
    fetchMock.mockResolvedValueOnce(
      jsonResponse(429, { error: { code: "quota_exceeded", message: "You've used this period's transcriptions." } }),
    );

    render(<TryClient />);
    fireEvent.change(screen.getByLabelText("Video link"), { target: { value: LINK } });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe" }));

    expect(await screen.findByRole("heading", { level: 2, name: "Your limit is reached" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "See plans and limits" }).getAttribute("href")).toBe("/plans");
  });

  it("rejects an invalid link before calling the API", () => {
    render(<TryClient />);
    fireEvent.change(screen.getByLabelText("Video link"), { target: { value: "not a link" } });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe" }));
    expect(screen.getByText(/Paste a full public video link, starting with https/)).toBeTruthy();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("offers audio formats in the picker and says so", () => {
    const { container } = render(<TryClient />);
    expect(screen.getByRole("heading", { level: 2, name: "Or upload an audio or video file" })).toBeTruthy();
    const accept = container.querySelector('input[type="file"]')?.getAttribute("accept") ?? "";
    for (const extension of [".ogg", ".opus", ".flac", ".aac", ".amr", ".m4a", ".mp3", ".wav", ".mp4"]) {
      expect(accept.split(",")).toContain(extension);
    }
    expect(screen.getAllByText(/Audio: MP3, M4A, WAV, OGG, OPUS, FLAC, AAC, AMR\. Video: MP4, MOV, WebM\./).length).toBeGreaterThan(0);
  });

  it("rejects unsupported file types locally", () => {
    const { container } = render(<TryClient />);
    const input = container.querySelector('input[type="file"]') as HTMLInputElement;
    const file = new File(["data"], "notes.pdf", { type: "application/pdf" });
    fireEvent.change(input, { target: { files: [file] } });
    expect(screen.getByText(/This file type isn't supported/)).toBeTruthy();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("gives up politely when the job runs past the wait limit", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-timeout1" }))
      .mockResolvedValue(jsonResponse(202, { status: "processing", job_id: "job-timeout1" }));

    visitFromForm();
    render(<TryClient initialUrl={LINK} pollIntervalMs={1} maxWaitMs={0} />);

    expect(await screen.findByRole("heading", { level: 2, name: "Still working on it" })).toBeTruthy();
    expect(screen.getByText(/We stopped checking after 10 minutes/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Check again" })).toBeTruthy();
  });

  it("resumes an existing job from the address without posting again", async () => {
    fetchMock.mockResolvedValueOnce(
      jsonResponse(200, { status: "completed", job_id: "job-resume01", transcription }),
    );

    visit({ job: "job-resume01" });
    render(<TryClient pollIntervalMs={1} maxWaitMs={60_000} />);

    expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe("/api/v1/transcriptions/job-resume01");
  });

  it("resumes a production job id with one GET and no POST", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { status: "completed", job_id: REAL_JOB_ID, transcription }));

    visit({ job: REAL_JOB_ID });
    render(<TryClient pollIntervalMs={1} maxWaitMs={60_000} />);

    expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(`/api/v1/transcriptions/${REAL_JOB_ID}`);
    expect((fetchMock.mock.calls[0]?.[1] as RequestInit).method).toBe("GET");
    expect(fetchMock.mock.calls.some((call) => (call[1] as RequestInit | undefined)?.method === "POST")).toBe(false);
  });

  it("does not post when the address has both a link and a production job id", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { status: "completed", job_id: REAL_JOB_ID, transcription }));

    visit({ url: LINK, job: REAL_JOB_ID });
    render(<TryClient initialUrl={LINK} pollIntervalMs={1} maxWaitMs={60_000} />);

    expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
    expect(fetchMock.mock.calls.some((call) => (call[1] as RequestInit | undefined)?.method === "POST")).toBe(false);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(`/api/v1/transcriptions/${REAL_JOB_ID}`);
  });

  it("fills in a link that came from another site, and starts it only on a click", async () => {
    visit({ url: LINK });
    render(<TryClient pollIntervalMs={1} />);
    expect(await screen.findByDisplayValue(LINK)).toBeTruthy();
    expect(fetchMock).not.toHaveBeenCalled();
    fetchMock.mockResolvedValue(jsonResponse(200, { status: "completed", job_id: "job-abcdef12", transcription }));
    fireEvent.click(screen.getByRole("button", { name: "Transcribe" }));
    expect(await screen.findByText("Transcript ready.")).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("does not start a request for an unusable address-bar link", async () => {
    visit({ url: "javascript:alert(1)" });
    render(<TryClient initialUrl="javascript:alert(1)" />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(fetchMock).not.toHaveBeenCalled();
    expect((screen.getByLabelText("Video link") as HTMLInputElement).value).toBe("javascript:alert(1)");
  });

  describe("coming back to the page", () => {
    const methods = (): unknown[] => fetchMock.mock.calls.map((call) => (call[1] as RequestInit | undefined)?.method);
    const completed = () => jsonResponse(200, { status: "completed", job_id: REAL_JOB_ID, transcription });

    // The router restores the props the page was first opened with; the address has gained the job since.
    it("reads the job in the address and starts nothing, whatever the restored props say", async () => {
      for (const props of [{ initialUrl: LINK }, {}]) {
        fetchMock.mockReset();
        fetchMock.mockImplementation(async () => completed());
        visit({ url: LINK, job: REAL_JOB_ID });
        const view = render(
          <StrictMode>
            <TryClient {...props} pollIntervalMs={1} />
          </StrictMode>,
        );
        expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
        expect(new Set(methods())).toEqual(new Set(["GET"]));
        view.unmount();
      }
    });

    it("starts nothing when the job in the address is damaged", async () => {
      visit({ url: LINK, job: "job/../1" });
      render(<TryClient initialUrl={LINK} />);
      await act(async () => undefined);
      expect(fetchMock).not.toHaveBeenCalled();
      expect((screen.getByLabelText("Video link") as HTMLInputElement).value).toBe(LINK);
    });

    it("does not send an old link again when the address no longer has it", async () => {
      render(<TryClient initialUrl={LINK} />);
      await act(async () => undefined);
      expect(fetchMock).not.toHaveBeenCalled();
      expect((screen.getByLabelText("Video link") as HTMLInputElement).value).toBe("");
    });

    it("sends a link from the homepage form once, in strict mode too, and shows its result", async () => {
      fetchMock.mockImplementation(async () => completed());
      visitFromForm();
      render(
        <StrictMode>
          <TryClient initialUrl={LINK} pollIntervalMs={1} />
        </StrictMode>,
      );
      expect(await screen.findByRole("heading", { level: 2, name: "Captions example" })).toBeTruthy();
      expect(methods()).toEqual(["POST"]);
    });

    it("leaves the address of the next page alone when an answer comes after the person has left", async () => {
      let answer: (value: Response) => void = () => undefined;
      fetchMock.mockReturnValueOnce(new Promise<Response>((resolve) => (answer = resolve)));
      visitFromForm();
      const view = render(<TryClient initialUrl={LINK} pollIntervalMs={1} />);
      view.unmount();
      window.history.replaceState(null, "", "/pricing");
      await act(async () => answer(jsonResponse(202, { status: "processing", job_id: "job-late0001" })));
      expect(window.location.pathname).toBe("/pricing");
      expect(methods()).toEqual(["POST"]);
    });
  });

  describe("a transcript that covers part of the recording", () => {
    const partial = { transcribed_seconds: 600, total_seconds: 8043, limited_by: "credits", can_continue: true };
    const partialJob = (changes: object = {}, sourceUrl: string | null = LINK) =>
      jsonResponse(200, {
        status: "completed",
        job_id: "job-partial1",
        transcription: { ...transcription, metadata: { ...transcription.metadata, source_url: sourceUrl }, partial: { ...partial, ...changes } },
      });
    const posts = (): unknown[] =>
      fetchMock.mock.calls
        .map((call) => call[1] as RequestInit | undefined)
        .filter((init) => init?.method === "POST")
        .map((init) => JSON.parse(String(init?.body)));
    const continueButton = () => screen.findByRole("button", { name: "Continue this transcript" });

    it("says so, without a continue button when nothing more can be had", async () => {
      fetchMock.mockResolvedValueOnce(partialJob({ can_continue: false, limited_by: "length" }));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      expect(await screen.findByRole("heading", { name: "This transcript covers the first 10:00 of 2:14:03." })).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Continue this transcript" })).toBeNull();
      expect(screen.getByRole("link", { name: "See plans and limits" })).toBeTruthy();
    });

    it("sends the same link again, shows the working state, then the longer transcript", async () => {
      let finish: (value: Response) => void = () => undefined;
      fetchMock
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-partial1" }))
        .mockReturnValueOnce(new Promise<Response>((resolve) => (finish = resolve)));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      fireEvent.click(await continueButton());
      expect(await screen.findByRole("heading", { name: "Transcribing" })).toBeTruthy();
      expect(posts()).toEqual([{ url: LINK, language: "auto" }]);
      finish(jsonResponse(200, { status: "completed", job_id: "job-partial1", transcription: { ...transcription, partial: null } }));
      expect(await screen.findByText("Transcript ready.")).toBeTruthy();
      expect(screen.queryByText(/This transcript covers/)).toBeNull();
    });

    it("continues in the language the job was started with", async () => {
      fetchMock.mockResolvedValueOnce(partialJob()).mockResolvedValue(partialJob());
      visit({ url: LINK, lang: "el", job: "job-partial1" });
      const view = render(<TryClient initialUrl={LINK} pollIntervalMs={1} />);
      expect(await continueButton()).toBeTruthy();
      expect(window.location.search).toBe(`?url=${encodeURIComponent(LINK)}&lang=el&job=job-partial1`);
      fireEvent.click(await continueButton());
      await waitFor(() => expect(posts()).toEqual([{ url: LINK, language: "el" }]));
      view.unmount();

      fetchMock.mockReset();
      fetchMock.mockResolvedValue(partialJob({ language: "fr" }));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      fireEvent.click(await continueButton());
      await waitFor(() => expect(posts()).toEqual([{ url: LINK, language: "fr" }]));
    });

    it("keeps the transcript on the page when the request to continue is refused", async () => {
      fetchMock
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(jsonResponse(429, { error: { code: "rate_limited", message: "Too many requests in a short time." } }));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      fireEvent.click(await continueButton());
      expect((await screen.findByRole("alert")).textContent).toContain("Too many requests in a short time.");
      expect(screen.getByText("Hello $10 world")).toBeTruthy();
      expect(await continueButton()).toBeTruthy();
    });

    it("starts nothing when the transcript is no longer stored", async () => {
      fetchMock
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(jsonResponse(404, { error: { code: "job_not_found", message: "No such job." } }));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      fireEvent.click(await continueButton());
      expect((await screen.findByRole("alert")).textContent).toContain("No credits were used.");
      expect(posts()).toEqual([]);
      expect(screen.getByText("Hello $10 world")).toBeTruthy();
    });

    it("says so when the run ended without adding anything", async () => {
      fetchMock
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(partialJob())
        .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-partial1" }))
        .mockResolvedValueOnce(partialJob());
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      fireEvent.click(await continueButton());
      expect((await screen.findByRole("alert")).textContent).toBe(
        "Nothing could be added this time. The transcript is as it was, and no credits were used.",
      );
    });

    it("keeps the transcript, and knows it was continuing, when the run outlasts the wait", async () => {
      const processing = () => jsonResponse(202, { status: "processing", job_id: "job-partial1" });
      const notFound = () => jsonResponse(404, { error: { code: "job_not_found", message: "No such job." } });
      for (const { after, says } of [
        { after: partialJob, says: "Nothing could be added this time." },
        { after: notFound, says: /./ },
      ]) {
        fetchMock.mockReset();
        fetchMock.mockResolvedValueOnce(partialJob()).mockResolvedValueOnce(partialJob()).mockResolvedValueOnce(processing()).mockResolvedValueOnce(processing());
        visit({ job: "job-partial1" });
        const view = render(<TryClient pollIntervalMs={1} maxWaitMs={0} />);
        fireEvent.click(await continueButton());
        expect(await screen.findByRole("heading", { name: "Still working on it" })).toBeTruthy();
        expect(screen.getByText("Hello $10 world")).toBeTruthy();

        fetchMock.mockResolvedValueOnce(after());
        fireEvent.click(screen.getByRole("button", { name: "Check again" }));
        expect((await screen.findByRole("alert")).textContent).toMatch(says);
        expect(screen.getByText("Hello $10 world")).toBeTruthy();
        expect(await continueButton()).toBeTruthy();
        view.unmount();
      }
    });

    it("keeps the transcript, its address and its language when the answer is another job", async () => {
      for (const answer of [
        jsonResponse(202, { status: "processing", job_id: "job-other001" }),
        jsonResponse(200, { status: "completed", job_id: "job-other001", transcription: { ...transcription, segments: [] } }),
      ]) {
        fetchMock.mockReset();
        fetchMock.mockResolvedValueOnce(partialJob({ language: "fr" })).mockResolvedValueOnce(partialJob()).mockResolvedValueOnce(answer);
        visit({ url: LINK, lang: "el", job: "job-partial1" });
        const address = window.location.search;
        const view = render(<TryClient initialUrl={LINK} pollIntervalMs={1} />);
        fireEvent.click(await continueButton());
        expect((await screen.findByRole("alert")).textContent).toBe(
          "This transcript could not be continued, so the link was started as a new one. This one may have expired, or it was made in another account. Open the new transcript",
        );
        const other = new URL((screen.getByRole("link", { name: "Open the new transcript" }) as HTMLAnchorElement).href);
        expect(Object.fromEntries(other.searchParams)).toEqual({ url: LINK, lang: "fr", job: "job-other001" });
        expect(screen.getByText("Hello $10 world")).toBeTruthy();
        expect(window.location.search).toBe(address);
        expect(fetchMock).toHaveBeenCalledTimes(3);
        expect(await continueButton()).toBeTruthy();
        view.unmount();
      }
    });

    describe("keyboard focus", () => {
      const focused = (): string => document.activeElement?.textContent ?? "";
      let finish: (value: Response) => void = () => undefined;

      async function continueIt(): Promise<void> {
        fetchMock
          .mockResolvedValueOnce(partialJob())
          .mockResolvedValueOnce(partialJob())
          .mockResolvedValueOnce(jsonResponse(202, { status: "processing", job_id: "job-partial1" }))
          .mockReturnValueOnce(new Promise<Response>((resolve) => (finish = resolve)));
        visit({ job: "job-partial1" });
        render(
          <>
            <a href="/pricing">Pricing</a>
            <TryClient pollIntervalMs={1} />
          </>,
        );
        const button = await continueButton();
        expect(document.activeElement).toBe(document.body);
        button.focus();
        fireEvent.click(button);
      }

      it("moves to the working panel, then to the result", async () => {
        await continueIt();
        expect(focused()).toBe("Starting your transcript");
        await waitFor(() => expect(focused()).toBe("Transcribing"));
        finish(jsonResponse(200, { status: "completed", job_id: "job-partial1", transcription: { ...transcription, partial: null } }));
        await waitFor(() => expect(focused()).toBe("Transcript ready."));
      });

      it("is not taken from a person who has moved on", async () => {
        await continueIt();
        await screen.findByRole("heading", { name: "Transcribing" });
        screen.getByRole("link", { name: "Pricing" }).focus();
        finish(jsonResponse(200, { status: "completed", job_id: "job-partial1", transcription: { ...transcription, partial: null } }));
        expect(await screen.findByText("Transcript ready.")).toBeTruthy();
        expect(focused()).toBe("Pricing");
      });
    });

    it("has no continue button when the link is not known", async () => {
      fetchMock.mockResolvedValueOnce(partialJob({}, null));
      visit({ job: "job-partial1" });
      render(<TryClient pollIntervalMs={1} />);
      expect(await screen.findByRole("link", { name: "See plans and limits" })).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Continue this transcript" })).toBeNull();
    });
  });
});
