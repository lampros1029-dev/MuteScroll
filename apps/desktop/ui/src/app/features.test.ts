import { describe, expect, it, vi } from "vitest";
import { catalogs } from "../copy";
import { copy } from "../copy/en";
import { copyEl } from "../copy/el";
import { LANGUAGE_CODES } from "../languages";
import type { Citation, ImportItem, Library, Segment, Transcript } from "../ipc/bindings";
import { looksLikeTranscript, markSamples, membersOf, outcomeLabel, reportCounts } from "./library";
import {
  acceptsEvent,
  answerForCopy,
  answerParts,
  applyDone,
  citationLabel,
  defaultScopeLabel,
  finishedChat,
  isRefusal,
  quotedLines,
  stoppedNote,
  visibleBadges,
  type Turn,
} from "./screens/Ask";
import { DEFAULT_CHATBOT, newChatbotId, profileForSave } from "./screens/Chatbot";
import {
  assistantName,
  ASSISTANT_IDS,
  logClientName,
  logTime,
  MORE_ASSISTANTS,
  normalizeClientId,
} from "./screens/Connect";
import { articlesFor, filterArticles, shortcuts } from "./screens/Help";
import { hoursText, librarySummary, statusText } from "./screens/Libraries";
import { citedPassage, focusFromStamp, focusIndex, markUncertain, segmentAt } from "./screens/Reader";
import { confidenceLabel, creatorsOf, labDetails, modeLabel, refineResults } from "./screens/Search";

const segments: Segment[] = [
  { idx: 0, start_ms: 0, end_ms: 4000, speaker: "Speaker 1", text: "a" },
  { idx: 1, start_ms: 754_000, end_ms: 758_000, speaker: "Speaker 1", text: "b" },
  { idx: 2, start_ms: null, end_ms: null, speaker: null, text: "untimed" },
  { idx: 3, start_ms: 900_000, end_ms: 905_000, speaker: "Speaker 2", text: "c" },
];

describe("Reader", () => {
  it("opens at the line that was being said at that second", () => {
    expect(segmentAt(segments, 754_000)).toBe(1);
    expect(segmentAt(segments, 800_000)).toBe(1);
    expect(segmentAt(segments, 901_000)).toBe(3);
    expect(segmentAt(segments, null)).toBe(-1);
  });

  it("marks uncertain words without changing the text", () => {
    const parts = markUncertain("Pricing stays for 1,000 people and the archive.", [{ text: "archive" }]);
    expect(parts.map((part) => part.text).join("")).toBe("Pricing stays for 1,000 people and the archive.");
    expect(parts.filter((part) => part.uncertain).map((part) => part.text)).toEqual(["archive"]);
    expect(markUncertain("plain", [])).toEqual([{ text: "plain", uncertain: false }]);
    expect(markUncertain("a (b) c", [{ text: "(b)" }]).some((part) => part.uncertain)).toBe(true);
  });

  it("copies a cited passage with title, timestamp, source link and footer", () => {
    const text = citedPassage(
      { text: "We kept the words.", timestamp: "12:34", start_ms: 754_000, source_url: "https://example.org/v" },
      "Sample interview",
      copy,
    );
    expect(text).toBe(`“We kept the words.”\n— Sample interview @ 12:34\nhttps://example.org/v?t=754\n${copy.copyFooter}`);
  });
});

describe("Ask", () => {
  it("splits answers into lines and [n] citation markers", () => {
    expect(answerParts("First [1] and [2].\n\n- Second")).toEqual([
      [
        { text: "First ", n: null },
        { text: "[1]", n: 1 },
        { text: " and ", n: null },
        { text: "[2]", n: 2 },
        { text: ".", n: null },
      ],
      [{ text: "- Second", n: null }],
    ]);
  });

  it("recognises refusals", () => {
    expect(isRefusal("Your transcripts don't cover this.")).toBe(true);
    expect(isRefusal("Οι απομαγνητοφωνήσεις σου δεν καλύπτουν αυτό το θέμα.")).toBe(true);
    expect(isRefusal("Not found in your transcripts.")).toBe(true);
    expect(isRefusal("Pricing stays the same. [1]")).toBe(false);
  });

  it("labels citations [n] Title @ mm:ss and copies answers with the AI label and sources", () => {
    const citation: Citation = { n: 1, transcript_id: "t", title: "Talk", timestamp: "12:34", text: "q" };
    expect(citationLabel(citation, "Talk")).toBe("[1] Talk @ 12:34");
    const turn: Turn = {
      key: "k",
      question: "Q",
      answer: "A [1]",
      citations: [citation],
      label: "AI answer from Qwen3.5-2B on this PC",
      confidence: "medium",
      refused: false,
      stopped: false,
      summary: false,
      flags: [],
      status: "done",
      error: null,
      progress: null,
      closest: [],
    };
    expect(answerForCopy(turn, () => "Talk", copy)).toBe(
      `A [1]\n\nAI answer from Qwen3.5-2B on this PC\n\n[1] Talk @ 12:34: “q”\n\n${copy.copyFooter}`,
    );
  });
});

describe("Ask details from the real app (24 Dec)", () => {
  it("says nothing was written when Stop came before the first word", () => {
    expect(stoppedNote({ answer: "" }, copy)).toBe(copy.askStoppedEmpty);
    expect(stoppedNote({ answer: "  " }, copyEl)).toBe(copyEl.askStoppedEmpty);
    expect(stoppedNote({ answer: "Half an answer" }, copy)).toBe(copy.askStoppedNote);
  });

  it("keeps one quoted line per segment", () => {
    expect(quotedLines("[00:00] Speaker 1: a\n[00:10] Speaker 2: b\n\n")).toEqual([
      "[00:00] Speaker 1: a",
      "[00:10] Speaker 2: b",
    ]);
  });

  it("names a chat profile's libraries where it answers from", () => {
    const libraries = [
      { id: "lib_k", name: "Kitchen" },
      { id: "lib_s", name: "Sample library" },
    ];
    expect(defaultScopeLabel({ libraries: ["lib_k"] }, libraries, "All libraries")).toBe("Kitchen");
    expect(defaultScopeLabel({ libraries: ["lib_k", "lib_s"] }, libraries, "All libraries")).toBe("Kitchen, Sample library");
    expect(defaultScopeLabel({ libraries: [] }, libraries, "All libraries")).toBe("All libraries");
    expect(defaultScopeLabel({ libraries: ["gone"] }, libraries, "All libraries")).toBe("All libraries");
  });
});

describe("Ask outcomes", () => {
  const base: Turn = {
    key: "k",
    question: "Q",
    answer: "Partial",
    citations: [{ n: 1, transcript_id: "t", timestamp: "00:01", text: "early source" }],
    label: null,
    confidence: null,
    refused: false,
    stopped: false,
    summary: false,
    flags: [],
    status: "streaming",
    error: null,
    progress: { done: 1, total: 3 },
    closest: [],
  };

  it("keeps streamed text when the done payload is shorter, and ends the stream", () => {
    const next = applyDone(base, { citations: [], status: "stopped", stopped: true, answer: "Par" }, copy);
    expect(next).toMatchObject({ answer: "Partial", stopped: true, status: "done", progress: null });
    expect(next.citations).toHaveLength(1);
  });

  it("drops sources on a refusal and keeps the closest passages separately", () => {
    const next = applyDone(
      base,
      {
        answer: "Your transcripts don't cover this.",
        citations: [],
        status: "refused",
        closest: [{ n: 1, transcript_id: "t", timestamp: "00:05", text: "near" }],
      },
      copy,
    );
    expect(next.refused).toBe(true);
    expect(next.citations).toEqual([]);
    expect(next.closest).toHaveLength(1);
  });

  it("marks failures as errors and remembers the conversation", () => {
    expect(applyDone(base, { citations: [], status: "failed", error: "Ask is busy." }, copy).status).toBe("error");
    expect(applyDone(base, { citations: [], status: "answered", conversation_id: "c9" }, copy).conversationId).toBe("c9");
  });

  it("a finished answer keeps the chat that is on the screen", () => {
    const done = { citations: [], status: "answered", answer: "Partial, now whole.", conversation_id: "c9" };
    const own = finishedChat({ id: null, turns: [base] }, "k", done, copy);
    expect(own.id).toBe("c9");
    expect(own.turns[0]).toMatchObject({ answer: "Partial, now whole.", status: "done" });
    // Without an id (stopped before anything was stored) the chat stays the one it was.
    expect(finishedChat({ id: "c9", turns: [base] }, "k", { citations: [], stopped: true }, copy).id).toBe("c9");
    // The question is no longer on the screen: the next one belongs to the chat that is.
    const other = { id: "c2", turns: [{ ...base, key: "history-c2-0", status: "done" as const }] };
    expect(finishedChat(other, "k", done, copy)).toBe(other);
  });

  it("shows answer checks except low confidence and Stop, which have their own lines", () => {
    const turn = applyDone(
      base,
      {
        citations: [],
        status: "answered",
        badges: [
          { kind: "number_not_found", detail: "1,000 is not in the quoted lines.", value: "1,000" },
          { kind: "low_confidence", detail: "Low confidence.", value: null },
          { kind: "stopped", detail: "Stopped.", value: null },
        ],
      },
      copy,
    );
    expect(visibleBadges(turn)).toEqual(["1,000 is not in the quoted lines."]);
  });
});

describe("Chatbot editor", () => {
  it("trims starters, caps instructions at 600 characters and names unnamed profiles", () => {
    const saved = profileForSave(
      { ...DEFAULT_CHATBOT, name: "  ", instructions: "x".repeat(650) },
      [" one ", "", "two", "three", "four", "five"],
    );
    expect(saved.instructions).toHaveLength(600);
    expect(saved.starters).toEqual(["one", "two", "three", "four"]);
    expect(saved.name).toBe("New chat profile");
    vi.stubGlobal("window", { localStorage: { getItem: () => "de" } });
    expect(profileForSave({ ...DEFAULT_CHATBOT, name: "" }, []).name).toBe(catalogs.de.chatbotNewName);
    vi.unstubAllGlobals();
  });

  it("gives new profiles an unused id", () => {
    expect(newChatbotId([DEFAULT_CHATBOT])).toBe("chatbot-2");
    expect(newChatbotId([DEFAULT_CHATBOT, { ...DEFAULT_CHATBOT, id: "chatbot-2" }])).toBe("chatbot-3");
  });
});

describe("Libraries", () => {
  it("shows status by label, never by colour alone", () => {
    expect(statusText("embedding", 40, copy)).toBe("Adding meaning search 40%");
    expect(statusText("needs_title", null, copy)).toBe("Needs a title");
    expect(statusText(undefined, null, copy)).toBe("Ready to search");
    expect(hoursText(5_400_000, copy)).toBe("1.5 h");
    expect(hoursText(120_000, copy)).toBe("2 min");
    expect(hoursText(null, copy)).toBe("—");
  });
});

describe("Search", () => {
  it("names the search mode and confidence in plain words", () => {
    expect(modeLabel("hybrid", copy)).toBe("keyword and meaning search");
    expect(modeLabel("keyword", copy)).toBe("keyword search");
    expect(confidenceLabel("low", copy)).toBe("low");
    expect(labDetails({ id: "h", transcript_id: "t", timestamp: "", text: "", bm25_rank: 1, dense_rank: 4, score: 0.0321 }, copy)).toBe(
      "Keyword #1 · Meaning #4 · Score 0.032",
    );
  });
});

describe("Import", () => {
  it("recognises copied MuteScroll transcripts and ignores ordinary text", () => {
    expect(looksLikeTranscript("# Team call\n[00:05] Speaker 1: Hello.\n[01:10] Speaker 2: Pricing next.")).toBe(true);
    expect(looksLikeTranscript("**[00:05]** Speaker 1: Hi\n**[00:09]** Speaker 1: Bye")).toBe(true);
    expect(looksLikeTranscript("Just a sentence I copied.")).toBe(false);
    expect(looksLikeTranscript("12:30 lunch")).toBe(false);
  });

  it("counts outcomes and labels each row", () => {
    const items: ImportItem[] = [
      { file: "a.md", outcome: "added", transcript: null, reason: null, passages: 48 },
      { file: "b.md", outcome: "updated", transcript: null, reason: null, passages: null },
      { file: "c.md", outcome: "duplicate", transcript: null, reason: null, passages: null },
      { file: "d.pdf", outcome: "rejected", transcript: null, reason: null, passages: null },
    ];
    expect(reportCounts({ items })).toEqual({ added: 1, updated: 1, duplicate: 1, rejected: 1 });
    expect(items.map((item) => outcomeLabel(item, copy))).toEqual([
      "48 passages · ready to search",
      "Updated",
      "Already on this PC",
      "Rejected",
    ]);
  });
});

describe("Connect", () => {
  it("shows one assistant at a time with D11 names only inside the app", () => {
    expect(ASSISTANT_IDS).toEqual(["claude-code", "codex", "cursor", "claude-desktop", "vscode", "more"]);
    expect(ASSISTANT_IDS.map((id) => assistantName(id, copy))).toEqual([
      "Claude Code",
      "Codex",
      "Cursor",
      "Claude Desktop",
      "VS Code",
      "More assistants",
    ]);
    expect(normalizeClientId("claude")).toBe("claude-code");
    expect(MORE_ASSISTANTS).not.toContain("Grok");
  });

  it("names each assistant in the Connections log and writes the time in the app's language", () => {
    expect(logClientName("codex", copy)).toBe("Codex");
    expect(logClientName("E2E  Test\nClient", copy)).toBe("E2E Test Client");
    expect(logClientName("   ", copy)).toBe("More assistants");
    const at = "2026-12-24T04:41:24Z";
    expect(logTime(at, "en")).not.toMatch(/π\.μ\.|μ\.μ\./);
    expect(logTime(at, "en")).toMatch(/2026/);
    expect(logTime(at, "el")).toMatch(/2026/);
    expect(logTime(at, "de")).toMatch(/24\.12\.2026/);
    expect(logTime("not a date", "en")).toBe("not a date");
  });
});

describe("Help", () => {
  it("shows the same articles in the same order in every language", () => {
    const en = articlesFor("en");
    const el = articlesFor("el");
    for (const code of LANGUAGE_CODES) {
      expect(articlesFor(code).map((article) => article.id), code).toEqual(en.map((article) => article.id));
    }
    expect(el.find((article) => article.id === "getting-started")?.markdown).not.toBe(
      en.find((article) => article.id === "getting-started")?.markdown,
    );
  });

  it("filters articles and lists keyboard shortcuts", () => {
    expect(filterArticles(articlesFor("en"), "uninstall").map((article) => article.id)).toContain("uninstall");
    expect(filterArticles(articlesFor("en"), "").length).toBe(articlesFor("en").length);
    expect(shortcuts(copy).map((item) => item.keys)).toEqual(["Ctrl+K", "Ctrl+V", "Enter", "Shift+Enter", "Esc"]);
  });
});

describe("Real IPC details (23 Dec)", () => {
  it("opens untimed citations at their paragraph (the core writes ¶ N, no timestamp)", () => {
    expect(focusFromStamp("[12:34]")).toEqual({ ms: 754_000, idx: null });
    expect(focusFromStamp("¶ 3, no timestamp")).toEqual({ ms: null, idx: 2 });
    expect(focusFromStamp(null)).toEqual({ ms: null, idx: null });
    expect(focusIndex(segments, { ms: null, idx: 2 })).toBe(2);
    expect(focusIndex(segments, { ms: 901_000, idx: null })).toBe(3);
    expect(focusIndex(segments, { ms: null, idx: 99 })).toBe(-1);
  });

  it("marks the sample from the UI's record, because the core sends no sample flag", () => {
    const transcripts: Transcript[] = [
      { id: "a", title: "Sample interview", language: "en", libraries: ["lib_s"] },
      { id: "b", title: "Mine", language: "el" },
    ];
    const libraries: Library[] = [
      { id: "lib_all", name: "All transcripts", shared: true, is_default: true },
      { id: "lib_s", name: "Sample library", shared: true },
    ];
    const marked = markSamples(transcripts, libraries, { transcripts: ["a"], library: "lib_s" });
    expect(marked.transcripts.map((item) => Boolean(item.is_sample))).toEqual([true, false]);
    expect(marked.libraries.map((item) => Boolean(item.is_sample))).toEqual([false, true]);
    expect(membersOf(libraries[0], transcripts).map((item) => item.id)).toEqual(["a", "b"]);
    expect(membersOf(libraries[1], transcripts).map((item) => item.id)).toEqual(["a"]);
  });

  it("sums length and languages from member transcripts when the core's library has no totals", () => {
    const transcripts: Transcript[] = [
      { id: "a", title: "A", language: "en", duration_ms: 1_800_000, libraries: ["lib_t"] },
      { id: "b", title: "B", language: "el", duration_ms: 3_600_000, libraries: ["lib_t"] },
      { id: "c", title: "C", language: "en", duration_ms: 60_000 },
    ];
    const talks: Library = { id: "lib_t", name: "Talks", shared: true, transcript_count: 2 };
    expect(librarySummary(talks, transcripts)).toEqual({ count: 2, totalMs: 5_400_000, languages: ["en", "el"] });
    const all: Library = { id: "lib_all", name: "All transcripts", shared: true, is_default: true };
    expect(librarySummary(all, transcripts)).toEqual({ count: 3, totalMs: 5_460_000, languages: ["en", "el"] });
    expect(librarySummary({ id: "x", name: "Empty", shared: true, transcript_count: 0 }, transcripts).totalMs).toBeNull();
  });

  it("lists each creator once for the search filter", () => {
    expect(creatorsOf([{ creator: "Maria" }, { creator: " Maria " }, { creator: null }, { creator: "Alex" }])).toEqual([
      "Alex",
      "Maria",
    ]);
  });

  it("takes chat:// events only for the running turn", () => {
    expect(acceptsEvent("k1", "k1", "k1")).toBe(true);
    expect(acceptsEvent("k1", "k1", undefined)).toBe(true);
    expect(acceptsEvent("k1", "k1", "k2")).toBe(false);
    expect(acceptsEvent(null, "k1", "k1")).toBe(false);
  });
});

describe("search refines its first results", () => {
  const answer = (rerank_mode: string) => ({ results: [], confidence: "high", search_mode: "hybrid", rerank_mode });

  it("shows the reranked order unless the list is in use or the reranker did not run", () => {
    const quick = answer("none");
    const better = answer("on");
    expect(refineResults(quick, better, false)).toBe(better);
    expect(refineResults(quick, better, true)).toBe(quick);
    expect(refineResults(quick, answer("fast mode"), false)).toBe(quick);
    // The quick search failed or was slower: anything is better than nothing.
    expect(refineResults(null, better, true)).toBe(better);
  });

  it("replaces results found by words alone with the ones found by meaning, without a reranker too", () => {
    const words = { ...answer("none"), search_mode: "keyword_only" };
    const meaning = answer("none");
    expect(refineResults(words, meaning, false)).toBe(meaning);
    expect(refineResults(words, meaning, true)).toBe(words);
    expect(refineResults(words, { ...words }, false)).toBe(words);
    expect(refineResults(meaning, { ...meaning }, false)).toBe(meaning);
  });
});
