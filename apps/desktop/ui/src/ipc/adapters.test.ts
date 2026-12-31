import { describe, expect, it } from "vitest";
import {
  doneFromEvents,
  importedTranscripts,
  isAnswerEventList,
  msFromStamp,
  sourceLink,
  stampFromMs,
  toChatbots,
  toChatTurns,
  toCitation,
  toConnectResult,
  toDelta,
  toDetected,
  toDone,
  toDownloadsScan,
  toImportReport,
  toLibraries,
  toOk,
  toPathResult,
  toPreview,
  toSearchResponse,
  toSegments,
  toSelfTest,
  toTranscripts,
} from "./adapters";
import { withArgAliases } from "./client";
import { cleanStamp, toChatStatus, toConversation, toSources, toStatus } from "./adapters";
import type { ChatbotProfile } from "./bindings";

const FALLBACK: ChatbotProfile = {
  id: "ask-my-transcripts",
  name: "Ask my transcripts",
  description: "Answers from the transcripts on this PC.",
  voice: "neutral",
  instructions: "",
  language: "auto",
  length: "normal",
  strictness: "balanced",
  starters: [],
};

describe("timestamps", () => {
  it("formats and parses mm:ss and hh:mm:ss", () => {
    expect(stampFromMs(754_000)).toBe("12:34");
    expect(stampFromMs(3_723_000)).toBe("01:02:03");
    expect(msFromStamp("12:34")).toBe(754_000);
    expect(msFromStamp("[01:02:03]")).toBe(3_723_000);
    expect(msFromStamp("¶ 12")).toBeNull();
    expect(msFromStamp(null)).toBeNull();
  });
});

describe("command arguments", () => {
  it("sends snake_case and camelCase keys so Tauri finds either", () => {
    expect(withArgAliases({ transcript_id: "t1", query: "x", request_id: "r" })).toEqual({
      transcript_id: "t1",
      transcriptId: "t1",
      query: "x",
      request_id: "r",
      requestId: "r",
    });
    expect(withArgAliases(undefined)).toBeUndefined();
  });
});

describe("transcripts and libraries", () => {
  it("reads Phase 1 tuples, records and wrapped lists", () => {
    expect(toTranscripts([["t1", "Talk", "el"]])).toEqual([{ id: "t1", title: "Talk", language: "el" }]);
    const listed = toTranscripts({
      transcripts: [{ transcript_id: "t2", title: "", language: null, duration_s: 90, chunk_count: 12, status: "embedding" }],
    });
    expect(listed[0]).toMatchObject({ id: "t2", title: "t2", duration_ms: 90_000, passages: 12, status: "embedding" });
    expect(toTranscripts({ nope: true })).toEqual([]);
  });

  it("reads libraries with counts and defaults sharing to on", () => {
    const libraries = toLibraries([{ id: "lib-a", name: "Talks", transcripts: 3 }, { name: "no id" }]);
    expect(libraries).toEqual([
      expect.objectContaining({ id: "lib-a", name: "Talks", shared: true, transcript_count: 3 }),
    ]);
  });
});

describe("import reports", () => {
  it("turns a Phase 1 transcript list into added rows", () => {
    const report = toImportReport([{ id: "a", title: "A", language: null }], ["a.txt"]);
    expect(report.items).toHaveLength(1);
    expect(report.items[0]).toMatchObject({ file: "a.txt", outcome: "added", reason: null, passages: null });
    expect(report.items[0].transcript).toMatchObject({ id: "a", title: "A" });
  });

  it("marks a re-import of a known transcript as updated", () => {
    const report = toImportReport([{ id: "a", title: "A" }], ["a.txt"], new Set(["a"]));
    expect(report.items[0].outcome).toBe("updated");
  });

  it("reads explicit outcomes and rejection reasons", () => {
    const report = toImportReport(
      {
        items: [
          { file: "x.md", outcome: "duplicate", transcript: { id: "x", title: "X" } },
          { file: "bad.pdf", rejected: "We couldn't read this file." },
          { path: "C:\\d\\y.srt", status: "added", transcript: { id: "y", title: "Y" }, passages: 48 },
        ],
      },
      [],
    );
    expect(report.items.map((item) => item.outcome)).toEqual(["duplicate", "rejected", "added"]);
    expect(report.items[1].reason).toBe("We couldn't read this file.");
    expect(report.items[2].passages).toBe(48);
    expect(importedTranscripts(report).map((item) => item.id)).toEqual(["x", "y"]);
  });

  it("reads Downloads scan results as paths", () => {
    expect(toDownloadsScan({ files: ["C:\\a.md", { path: "C:\\b.srt" }, 3] })).toEqual(["C:\\a.md", "C:\\b.srt"]);
    expect(toDownloadsScan([{ id: "sample-en", title: "Sample" }])).toEqual([]);
  });
});

describe("segments", () => {
  it("keeps display text and reads uncertain spans", () => {
    const segments = toSegments([
      { idx: 0, start_ms: 1000, end_ms: 2000, speaker: "Speaker 1", text: "We sold 1,000 units.", uncertain: [{ text: "units", reason: "low" }] },
      { start_ms: null, text: "Untimed paragraph." },
      { text: 5 },
    ]);
    expect(segments).toHaveLength(2);
    expect(segments[0].text).toBe("We sold 1,000 units.");
    expect(segments[0].uncertain).toEqual([{ text: "units", reason: "low" }]);
    expect(segments[1]).toMatchObject({ idx: 1, start_ms: null });
  });
});

describe("search", () => {
  it("reads hits with titles, times and lab details, and fills a timestamp from start_ms", () => {
    const response = toSearchResponse({
      results: [
        { public_id: "c1", transcript_id: "t", title: "Talk", start_ms: 754_000, snippet: "kept", bm25_rank: 1, dense_rank: 3 },
        { transcript_id: "t" },
      ],
      confidence: "low",
      search_mode: "hybrid",
    });
    expect(response.results).toHaveLength(1);
    expect(response.results[0]).toMatchObject({ id: "c1", timestamp: "12:34", text: "kept", bm25_rank: 1, dense_rank: 3 });
    expect(response.confidence).toBe("low");
    expect(response.search_mode).toBe("hybrid");
    expect(toSearchResponse(null)).toEqual({ results: [], confidence: "none", search_mode: "keyword", note: null, rerank_mode: "none", closest: [] });
  });

  it("keeps the closest passages of a search without a confident match apart from its results", () => {
    const response = toSearchResponse({
      results: [],
      confidence: "none",
      closest: [{ public_id: "c1", transcript_id: "t", title: "Talk", start_ms: 5_000, snippet: "near" }, { transcript_id: "t" }],
    });
    expect(response.results).toEqual([]);
    expect(response.closest).toHaveLength(1);
    expect(response.closest?.[0]).toMatchObject({ id: "c1", timestamp: "00:05", text: "near" });
  });

  it("names every speaker of a passage, not only the first", () => {
    const [both, one, none] = toSearchResponse({
      results: [
        { id: "a", transcript_id: "t", text: "x", speakers: ["Speaker 1", "Speaker 2"] },
        { id: "b", transcript_id: "t", text: "y", speakers: ["Speaker 2"] },
        { id: "c", transcript_id: "t", text: "z", speakers: [] },
      ],
    }).results;
    expect(both.speaker).toBe("Speaker 1, Speaker 2");
    expect(one.speaker).toBe("Speaker 2");
    expect(none.speaker).toBeNull();
  });

  it("builds source links only for https sources, with t= seconds", () => {
    expect(sourceLink({ source_url: "https://example.org/watch?v=1", start_ms: 754_000 })).toBe(
      "https://example.org/watch?v=1&t=754",
    );
    expect(sourceLink({ deep_link: "https://example.org/x?t=5" })).toBe("https://example.org/x?t=5");
    expect(sourceLink({ source_url: "http://example.org/x", start_ms: 1000 })).toBeNull();
    expect(sourceLink({ source_url: "javascript:alert(1)" })).toBeNull();
    expect(sourceLink({ source_url: null })).toBeNull();
  });
});

describe("answers", () => {
  it("reads the Phase 1 event list as a finished answer", () => {
    const events = [
      { kind: "status", text: "Looking through your transcripts." },
      { kind: "answer", text: "It was said here [1]" },
      { kind: "label", text: "Answer from the starter model on this PC" },
      { kind: "citation", text: JSON.stringify({ transcript_id: "t", timestamp: "18:02", text: "quote" }) },
    ];
    expect(isAnswerEventList(events)).toBe(true);
    expect(isAnswerEventList([{ kind: "status", text: "x" }])).toBe(false);
    const done = doneFromEvents(events);
    expect(done.answer).toBe("It was said here [1]");
    expect(done.label).toBe("Answer from the starter model on this PC");
    expect(done.citations).toEqual([expect.objectContaining({ transcript_id: "t", timestamp: "18:02", n: 1 })]);
  });

  it("reads streamed deltas and done payloads in several spellings", () => {
    expect(toDelta("tok")).toEqual({ text: "tok" });
    expect(toDelta({ delta: "a", turn_id: "r1" })).toEqual({ text: "a", request_id: "r1" });
    expect(toDelta({ nothing: true })).toBeNull();
    const done = toDone({
      request_id: "r1",
      answer: "Done.",
      citations: [{ transcript_id: "t", start_ms: 60_000, quote: "q", n: 2 }],
      ai_label: "AI answer from Qwen3.5-2B on this PC",
      cancelled: true,
      badges: [{ kind: "number_not_found", detail: "1,000 is not in the quoted lines.", value: "1,000" }],
    });
    expect(done).toMatchObject({ request_id: "r1", answer: "Done.", label: "AI answer from Qwen3.5-2B on this PC", stopped: true });
    expect(done.citations[0]).toMatchObject({ timestamp: "01:00", text: "q", n: 2 });
    expect(done.flags).toEqual(["1,000 is not in the quoted lines."]);
    expect(done.badges).toEqual([{ kind: "number_not_found", detail: "1,000 is not in the quoted lines.", value: "1,000" }]);
  });

  it("ignores citations that are not JSON", () => {
    expect(toCitation("not json")).toBeNull();
  });

  it("reads recent chats as turns or plain strings", () => {
    expect(toChatTurns(["Where?"])).toEqual([{ question: "Where?", answer: "" }]);
    expect(toChatTurns([{ question: "Q", answer: "A", chatbot_id: "b1" }])[0]).toMatchObject({ question: "Q", answer: "A", chatbot: "b1" });
  });
});

describe("chatbots", () => {
  it("fills missing fields, caps instructions and starters, and reads a single profile", () => {
    const list = toChatbots(
      [{ id: "b1", name: "", voice: "pirate", instructions: "x".repeat(700), starters: ["1", "2", "3", "4", "5"] }],
      FALLBACK,
    );
    expect(list[0]).toMatchObject({ id: "b1", name: "Ask my transcripts", voice: "neutral" });
    expect(list[0].instructions).toHaveLength(600);
    expect(list[0].starters).toHaveLength(4);
    expect(toChatbots({ id: "solo", name: "Solo" }, FALLBACK).map((item) => item.id)).toEqual(["solo"]);
  });
});

describe("connect", () => {
  it("reads detection rows, previews, results and self-tests", () => {
    expect(toDetected([{ id: "claude", found: true }, { client: "codex", detected: false, configured: true }])).toEqual([
      { id: "claude", found: true, connected: undefined, needs_repair: false },
      { id: "codex", found: false, connected: true, needs_repair: false },
    ]);
    expect(toDetected([{ id: "cursor", label: "Cursor", found: true, connected: true, needs_repair: true, config: null }])).toEqual([
      { id: "cursor", label: "Cursor", found: true, connected: true, needs_repair: true },
    ]);
    expect(toPreview("claude mcp add ...")).toMatchObject({ snippet: "claude mcp add ..." });
    expect(toPreview({ summary: "Adds one entry", diff: "+ x", path: "C:\\c.json" })).toMatchObject({
      summary: "Adds one entry",
      snippet: "+ x",
      path: "C:\\c.json",
    });
    expect(toConnectResult(true)).toMatchObject({ ok: true });
    expect(toConnectResult({ ok: false, error: "unreadable", manual: "{}" })).toMatchObject({
      ok: false,
      message: "unreadable",
      snippet: "{}",
    });
    expect(toSelfTest(true)).toEqual({ ok: true, notes: [] });
    expect(toSelfTest({ passed: false, checks: ["pipe missing"] })).toEqual({ ok: false, notes: ["pipe missing"] });
  });

  it("reads action results as ok and paths", () => {
    expect(toOk(true)).toBe(true);
    expect(toOk({ ok: false })).toBe(false);
    expect(toOk("C:\\backup.zip")).toBe(true);
    expect(toPathResult("C:\\backup.zip")).toBe("C:\\backup.zip");
    expect(toPathResult({ path: "D:\\pack" })).toBe("D:\\pack");
    expect(toPathResult(true)).toBeNull();
  });
});

describe("published Rust shapes (lanes L1, L3, L5)", () => {
  it("shows bracketed core timestamps without brackets and maps engine statuses", () => {
    expect(cleanStamp("[12:34]")).toBe("12:34");
    expect(cleanStamp("[01:02:03]")).toBe("01:02:03");
    expect(cleanStamp("¶ 3, no timestamp")).toBe("¶ 3, no timestamp");
    expect(toStatus("indexed")).toBe("ready");
    expect(toStatus("error")).toBe("failed");
    expect(toStatus("embedding")).toBe("embedding");
    expect(toStatus("weird")).toBeUndefined();
  });

  it("reads L1 transcripts, libraries, verdicts and TranscriptText reads", () => {
    const [transcript] = toTranscripts([
      { id: "t", title: "T", language: "el", duration_s: 61.5, chunk_count: 9, status: "indexed", added_at: 1_766_000_000_000, libraries: ["l1"] },
    ]);
    expect(transcript).toMatchObject({ duration_ms: 61_500, passages: 9, status: "ready", libraries: ["l1"] });
    expect(transcript.added_at).toBe(new Date(1_766_000_000_000).toISOString());
    expect(toLibraries([{ id: "lib_all", name: "All transcripts", shared: true, is_default: true, transcript_count: 4 }])[0]).toMatchObject({
      is_default: true,
      transcript_count: 4,
    });
    const report = toImportReport(
      [
        { file: "a.md", verdict: "imported", transcript: { id: "a", title: "A" }, chunks: 12 },
        { file: "b.json", verdict: "upgraded", transcript: { id: "b", title: "B" } },
        { file: "c.pdf", verdict: "rejected", reason: "Not a MuteScroll export." },
      ],
      [],
    );
    expect(report.items.map((item) => item.outcome)).toEqual(["added", "updated", "rejected"]);
    expect(report.items[0].passages).toBe(12);
    const segments = toSegments({
      transcript: { id: "t", title: "T" },
      segments: [{ idx: 0, start_ms: 1000, timestamp: "[00:01]", text: "the archive", uncertain_words: ["archive"] }],
      text: "[00:01] the archive",
    });
    expect(segments[0].uncertain).toEqual([{ text: "archive" }]);
  });

  it("uses a search hit's seek link only when it points at the source", () => {
    const [source, reader] = toSearchResponse({
      results: [
        { id: "1", transcript_id: "t", timestamp: "[12:34]", text: "a", link: "https://example.org/v?t=754", link_kind: "source" },
        { id: "2", transcript_id: "t", timestamp: "[00:01]", text: "b", link: "mutescroll-desktop://open?transcript=t&t=1", link_kind: "reader" },
      ],
      search_mode: "partial_hybrid",
      note: "No confident match.",
    }).results;
    expect(source.timestamp).toBe("12:34");
    expect(sourceLink(source)).toBe("https://example.org/v?t=754");
    expect(sourceLink(reader)).toBeNull();
    expect(toSearchResponse({ results: [], note: "No confident match." }).note).toBe("No confident match.");
  });

  it("reads L3 answer sources: the quote is shown and source_url is already the seek link", () => {
    const citation = toCitation({
      n: 2,
      transcript_id: "t",
      title: "Talk",
      timestamp: "[15:00]",
      text: "window of several lines",
      quote: "the hit line",
      source_url: "https://example.org/v?start=900",
      open_url: "mutescroll-desktop://open?transcript=t&t=900",
    });
    expect(citation).toMatchObject({ n: 2, timestamp: "15:00", text: "the hit line", deep_link: "https://example.org/v?start=900", source_url: null });
    expect(sourceLink(citation ?? {})).toBe("https://example.org/v?start=900");
  });

  it("reads an L3 ChatDone with status, closest passages, candidates and conversation", () => {
    const refused = toDone({
      request_id: "r",
      kind: "answer",
      status: "refused",
      text: "Your transcripts don't cover this.",
      sources: [],
      citations: [],
      closest: [{ n: 1, transcript_id: "t", title: "T", timestamp: "[00:05]", text: "near", open_url: "x" }],
      label: "",
      confidence: "none",
      conversation_id: "c1",
    });
    expect(refused).toMatchObject({ refused: true, status: "refused", label: null, conversation_id: "c1" });
    expect(refused.closest?.[0]).toMatchObject({ timestamp: "00:05", text: "near" });
    const pick = toDone({ status: "pick_transcript", kind: "summary", text: "Which one?", candidates: [{ id: "a", title: "A" }] });
    expect(pick.summary).toBe(true);
    expect(pick.candidates?.map((item) => item.id)).toEqual(["a"]);
    const answered = toDone({ status: "answered", text: "x [1]", sources: [{ n: 1, transcript_id: "t", title: "T", timestamp: "[00:01]", text: "s" }], citations: [] });
    expect(answered.citations).toHaveLength(1);
  });

  it("reads chat://sources, chat://status and chat_get conversations", () => {
    expect(toSources({ request_id: "r", sources: [{ n: 1, transcript_id: "t", timestamp: "[00:01]", text: "s" }], confidence: "high" })).toMatchObject({
      request_id: "r",
      confidence: "high",
    });
    expect(toChatStatus({ request_id: "r", kind: "queued", text: "Waiting for the previous answer to finish." })).toEqual({
      request_id: "r",
      kind: "queued",
      text: "Waiting for the previous answer to finish.",
    });
    const turns = toConversation([
      { role: "user", text: "Q1" },
      { role: "assistant", text: "A1", citations: [], label: "AI answer from Qwen3.5-2B on this PC", status: "answered", conversation_id: "c" },
      { role: "user", text: "Q2" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0].question).toBe("Q1");
    expect(turns[0].done).toMatchObject({ answer: "A1", label: "AI answer from Qwen3.5-2B on this PC", conversation_id: "c" });
  });

  it("treats a cancelled dialog as not done", () => {
    expect(toOk({ cancelled: true, path: null })).toBe(false);
    expect(toOk({ cancelled: false, path: "C:\\b.zip" })).toBe(true);
    expect(toPathResult({ cancelled: false, folder: "D:\\pack", files: ["a.md"] })).toBe("D:\\pack");
  });
});
