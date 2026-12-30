// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Transcription } from "../../lib/api/types";

import { TranscriptToolbar } from "./transcript-toolbar";

const STORAGE_KEY = "ms_export_settings";
const FORMATS = ["TXT", "Markdown", "DOCX", "SRT", "VTT", "JSON"];
const LONG_GREEK_TITLE = "Συνέντευξη για την επιχειρηματικότητα και τη διαχείριση χρημάτων: όλα όσα πρέπει να ξέρεις πριν ξεκινήσεις";

const transcription: Transcription = {
  metadata: { platform: "public", content_type: "video", title: LONG_GREEK_TITLE, author: null, duration_seconds: 74 },
  language: "el",
  method: "asr",
  transcript_text: "[00:00] SPEAKER_0: Καλημέρα.\n[00:07] SPEAKER_0: Κοστίζει 10 ευρώ.",
  segments: [
    { start: 0, end: 7.5, speaker: "SPEAKER_0", text: "Καλημέρα." },
    { start: 7.5, end: 15.2, speaker: "SPEAKER_0", text: "Κοστίζει 10 ευρώ." },
  ],
  uncertain_spans: [],
  on_screen_references: [],
  credits_charged: 1,
};

function show(overrides: Partial<Transcription> = {}) {
  return render(<TranscriptToolbar transcription={{ ...transcription, ...overrides }} jobId="job-1" sourceUrl={null} />);
}

const box = (name: string): HTMLInputElement => screen.getByRole("checkbox", { name }) as HTMLInputElement;
const radio = (name: string): HTMLInputElement => screen.getByRole("radio", { name }) as HTMLInputElement;
const exportQuery = (): string => screen.getByRole("link", { name: /^Download/ }).getAttribute("href")?.split("?")[1] ?? "";

describe("export area", () => {
  let copied: string[];

  beforeEach(() => {
    copied = [];
    vi.stubGlobal("navigator", { clipboard: { writeText: async (text: string) => void copied.push(text) } });
  });

  afterEach(() => {
    window.localStorage.clear();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  async function copy(label: string): Promise<string> {
    const before = copied.length;
    fireEvent.click(screen.getByRole("button", { name: label }));
    await waitFor(() => expect(copied).toHaveLength(before + 1));
    return copied.at(-1) ?? "";
  }

  it("names the area, the format choice and every setting", () => {
    show();
    const area = screen.getByRole("region", { name: "Export" });
    const formats = within(area).getByRole("radiogroup", { name: "Format" });
    expect(within(formats).getAllByRole("radio").map((input) => (input as HTMLInputElement).labels?.[0]?.textContent)).toEqual(FORMATS);
    // One native radio group, so Tab reaches it once and the arrow keys move inside it.
    expect(new Set(within(formats).getAllByRole("radio").map((input) => input.getAttribute("name"))).size).toBe(1);
    const settings = within(area).getByRole("group", { name: "Settings" });
    expect(within(settings).getAllByRole("checkbox").map((input) => (input as HTMLInputElement).labels?.[0]?.textContent)).toEqual([
      "Timestamps",
      "Join lines into paragraphs",
      "Title and details",
      "Speaker labels",
    ]);
  });

  it("starts with what people get today", async () => {
    show();
    expect(radio("TXT").checked).toBe(true);
    expect([box("Timestamps"), box("Join lines into paragraphs"), box("Title and details"), box("Speaker labels")].map((input) => input.checked)).toEqual([
      true,
      false,
      false,
      true,
    ]);
    expect(exportQuery()).toBe("format=txt");
    expect(await copy("Copy as text")).toBe(transcription.transcript_text);
  });

  it("copies the title and details exactly when the box shows them, for every format", async () => {
    show();
    for (const choice of [null, true, false]) {
      if (choice !== null && box("Title and details").checked !== choice) {
        fireEvent.click(radio("TXT"));
        fireEvent.click(box("Title and details"));
      }
      for (const format of FORMATS) {
        fireEvent.click(radio(format));
        const shown = box("Title and details").checked;
        expect(shown).toBe(choice ?? (format === "Markdown" || format === "DOCX"));
        for (const label of ["Copy as text", "Copy as Markdown"]) {
          expect((await copy(label)).includes(LONG_GREEK_TITLE)).toBe(shown);
        }
      }
    }
  });

  it("renames the download button and shows each format's own default for the details", () => {
    show();
    fireEvent.click(radio("Markdown"));
    expect(screen.getByRole("link", { name: "Download Markdown" })).toBeTruthy();
    expect(box("Title and details").checked).toBe(true);
    expect(exportQuery()).toBe("format=md");
    fireEvent.click(radio("DOCX"));
    expect(exportQuery()).toBe("format=docx&details=on");
  });

  it("puts each setting in the download address and in the copied text", async () => {
    show();
    fireEvent.click(box("Timestamps"));
    expect(exportQuery()).toBe("format=txt&timestamps=off");
    expect(await copy("Copy as text")).toBe("Speaker 1: Καλημέρα.\nSpeaker 1: Κοστίζει 10 ευρώ.");
    fireEvent.click(box("Join lines into paragraphs"));
    fireEvent.click(box("Speaker labels"));
    expect(exportQuery()).toBe("format=txt&timestamps=off&layout=paragraphs&speakers=off");
    expect(await copy("Copy as text")).toBe("Καλημέρα. Κοστίζει 10 ευρώ.");
    fireEvent.click(box("Title and details"));
    fireEvent.click(box("Title and details"));
    expect(await copy("Copy as Markdown")).toBe("Καλημέρα. Κοστίζει 10 ευρώ.\n");
  });

  it("keeps a details choice for every format once it is made", () => {
    show();
    fireEvent.click(box("Title and details"));
    expect(exportQuery()).toBe("format=txt&details=on");
    fireEvent.click(box("Title and details"));
    fireEvent.click(radio("Markdown"));
    expect(box("Title and details").checked).toBe(false);
    expect(exportQuery()).toBe("format=md&details=off");
  });

  it("disables what the format has no use for and says why", () => {
    show();
    const settings = screen.getByRole("group", { name: "Settings" });
    const note = document.getElementById(settings.getAttribute("aria-describedby") ?? "");
    expect(note?.textContent).toBe("");
    fireEvent.click(radio("SRT"));
    expect([box("Timestamps"), box("Join lines into paragraphs"), box("Title and details"), box("Speaker labels")].map((input) => input.disabled)).toEqual([
      true,
      true,
      true,
      false,
    ]);
    expect(note?.textContent).toBe("Subtitles always carry times. Copied text still follows the settings as shown here.");
    fireEvent.click(radio("JSON"));
    expect(box("Speaker labels").disabled).toBe(true);
    expect(note?.textContent).toContain("JSON always carries everything");
    fireEvent.click(radio("TXT"));
    expect(box("Timestamps").disabled).toBe(false);
    expect(note?.textContent).toBe("");
  });

  it("offers speaker labels only when the transcript has speakers", () => {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify({ speakers: false }));
    show({ segments: transcription.segments.map((segment) => ({ ...segment, speaker: null })) });
    expect(screen.queryByRole("checkbox", { name: "Speaker labels" })).toBeNull();
    expect(exportQuery()).toBe("format=txt");
  });

  it("still copies and exports when the transcript has no segments", async () => {
    show({ segments: [] });
    expect(screen.queryByRole("checkbox", { name: "Join lines into paragraphs" })).toBeNull();
    expect(screen.queryByRole("checkbox", { name: "Speaker labels" })).toBeNull();
    fireEvent.click(box("Timestamps"));
    expect(await copy("Copy as text")).toBe("SPEAKER_0: Καλημέρα.\nSPEAKER_0: Κοστίζει 10 ευρώ.");
  });

  it("remembers the choice for the next transcript", async () => {
    const first = show();
    fireEvent.click(radio("DOCX"));
    fireEvent.click(box("Timestamps"));
    first.unmount();
    show();
    await waitFor(() => expect(radio("DOCX").checked).toBe(true));
    expect(box("Timestamps").checked).toBe(false);
  });

  it("works with damaged or blocked storage", () => {
    window.localStorage.setItem(STORAGE_KEY, "{broken");
    show().unmount();
    for (const method of ["getItem", "setItem"] as const) {
      vi.spyOn(Storage.prototype, method).mockImplementation(() => {
        throw new Error("blocked");
      });
    }
    show();
    fireEvent.click(box("Timestamps"));
    expect(exportQuery()).toBe("format=txt&timestamps=off");
  });

  it("downloads with the chosen settings, and shows the plan message when the format is refused", async () => {
    const fetchMock = vi.fn(async () =>
      Response.json({ error: { code: "plan_required", message: "The Free plan can export plain text only." } }, { status: 403 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    show();
    fireEvent.click(radio("Markdown"));
    fireEvent.click(box("Timestamps"));
    fireEvent.click(screen.getByRole("link", { name: "Download Markdown" }));
    expect((await screen.findByRole("alert")).textContent).toBe("The Free plan can export plain text only.");
    expect(fetchMock).toHaveBeenCalledWith("/api/v1/transcriptions/job-1/export?format=md&timestamps=off");
    fireEvent.click(radio("TXT"));
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
