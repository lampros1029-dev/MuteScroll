import { beforeEach, describe, expect, it } from "vitest";
import { COMMANDS, EVENTS, OPTIONAL_COMMANDS } from "./bindings";
import {
  toAssistantsState,
  toConnectionLog,
  toConnectResult,
  toDetected,
  toDone,
  toImportReport,
  toLibraries,
  toPreview,
  toSearchResponse,
  toSegments,
  toTranscripts,
} from "./adapters";
import { mockedCommands, mockedOptionalCommands, mockInvoke, mockListen, resetMock } from "./mock";

function waitFor<T>(name: (typeof EVENTS)[keyof typeof EVENTS], predicate: (payload: T) => boolean, ms = 3000): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      stop();
      reject(new Error(`no ${name} event`));
    }, ms);
    const stop = mockListen<T>(name, (payload) => {
      if (predicate(payload)) {
        clearTimeout(timer);
        stop();
        resolve(payload);
      }
    });
  });
}

beforeEach(() => {
  resetMock();
});

describe("mocked IPC", () => {
  it("covers every frozen and optional command", async () => {
    expect(mockedCommands()).toEqual(COMMANDS);
    expect(mockedOptionalCommands()).toEqual(OPTIONAL_COMMANDS);
    for (const command of [...COMMANDS, ...OPTIONAL_COMMANDS]) {
      await expect(mockInvoke(command)).resolves.not.toBeUndefined();
    }
  });

  it("imports the sample, reports outcomes, and lists transcripts after a reload of the list", async () => {
    const first = toImportReport(await mockInvoke("import_sample"), []);
    expect(first.items.map((item) => item.outcome)).toEqual(["added", "added"]);
    const again = toImportReport(await mockInvoke("import_sample"), []);
    expect(again.items.map((item) => item.outcome)).toEqual(["duplicate", "duplicate"]);
    const listed = toTranscripts(await mockInvoke("transcript_list"));
    expect(listed.map((item) => item.title)).toEqual(["Sample interview", "Sample talk"]);
    // Like the core: the sample goes into "All transcripts" only, with no sample flag; the UI
    // groups it into its own library (library.tsx).
    const libraries = toLibraries(await mockInvoke("library_list"));
    expect(libraries.map((item) => [item.id, item.transcript_count])).toEqual([["lib_all", 2]]);
    expect(listed.some((item) => item.is_sample)).toBe(false);
    expect(first.items.map((item) => item.file)).toEqual(["sample-interview.txt", "sample-talk.txt"]);
  });

  it("rejects files that are not transcripts and keys job files by job id", async () => {
    const report = toImportReport(
      await mockInvoke("import_files", {
        paths: ["C:\\Downloads\\transcript-job_5f2c9a1e-8d3b.md", "C:\\Downloads\\photo.png"],
      }),
      [],
    );
    expect(report.items.map((item) => item.outcome)).toEqual(["added", "rejected"]);
    expect(report.items[0].transcript?.id).toBe("job-5f2c9a1e-8d3b");
    expect(report.items[1].reason).toContain("doesn't look like a MuteScroll export");
  });

  it("parses pasted [mm:ss] lines into timed segments", async () => {
    const report = toImportReport(
      await mockInvoke("import_paste", { text: "# Team call\n[00:05] Speaker 1: Hello.\n[01:10] Speaker 2: Pricing next." }),
      [],
    );
    const id = report.items[0].transcript?.id ?? "";
    expect(report.items[0].transcript?.title).toBe("Team call");
    const segments = toSegments(await mockInvoke("transcript_read", { id }));
    expect(segments.map((segment) => segment.start_ms)).toEqual([5000, 70_000]);
    expect(segments[1].speaker).toBe("Speaker 2");
  });

  it("filters search by library and language", async () => {
    await mockInvoke("import_sample");
    await mockInvoke("import_paste", { text: "[00:01] Speaker 1: We kept going." });
    const all = toSearchResponse(await mockInvoke("search_query", { query: "kept" }));
    expect(all.results.length).toBe(2);
    expect(all.results[0]).toMatchObject({ timestamp: "12:34", title: "Sample interview" });
    const grouped = await mockInvoke<{ id: string }>("library_create", { name: "Sample library" });
    await mockInvoke("library_add_transcripts", { id: grouped.id, transcript_ids: ["sample-en", "sample-el"] });
    const sampleOnly = toSearchResponse(await mockInvoke("search_query", { query: "kept", library: grouped.id }));
    expect(sampleOnly.results.map((hit) => hit.transcript_id)).toEqual(["sample-en"]);
    const byName = toSearchResponse(await mockInvoke("search_query", { query: "kept", library: "Sample library" }));
    expect(byName.results.map((hit) => hit.transcript_id)).toEqual(["sample-en"]);
    // Like the core: an unknown library is an error naming the valid ones, not a search of everything.
    await expect(mockInvoke("search_query", { query: "kept", library: "lib-missing" })).rejects.toMatch(/Unknown library/);
    const greek = toSearchResponse(await mockInvoke("search_query", { query: "απάντηση", language: "el" }));
    expect(greek.results.map((hit) => hit.transcript_id)).toEqual(["sample-el"]);
    const none = toSearchResponse(await mockInvoke("search_query", { query: "zebra" }));
    expect(none.confidence).toBe("none");
  });

  it("streams a cited answer over chat events and keeps it in recent questions", async () => {
    await mockInvoke("import_sample");
    const deltas: string[] = [];
    const stop = mockListen<{ text: string }>(EVENTS.chatDelta, (payload) => deltas.push(payload.text));
    const done = waitFor<unknown>(EVENTS.chatDone, () => true);
    const returned = await mockInvoke<unknown>("chat_ask", { question: "Where was it said?", request_id: "r-1" });
    expect(toDone(returned).request_id).toBe("r-1");
    const finished = toDone(await done);
    stop();
    expect(deltas.join("")).toBe(finished.answer);
    expect(finished.answer).toContain("The sample library says every answer shows where it was said.");
    expect(finished.citations[0]).toMatchObject({ timestamp: "18:02", title: "Sample interview", n: 1 });
    const history = await mockInvoke<Array<{ question: string }>>("chat_list");
    expect(history[0].question).toBe("Where was it said?");
  });

  it("refuses when the transcripts don't cover the question", async () => {
    await mockInvoke("import_sample");
    const done = waitFor<unknown>(EVENTS.chatDone, () => true);
    await mockInvoke("chat_ask", { question: "Who won the football final?", request_id: "r-2" });
    const finished = toDone(await done);
    expect(finished.answer).toBe("Your transcripts don't cover this.");
    expect(finished.refused).toBe(true);
    expect(finished.status).toBe("refused");
    expect(finished.citations).toEqual([]);
    expect(finished.closest?.length).toBeGreaterThan(0);
  });

  it("stops a running answer and reports what was written", async () => {
    await mockInvoke("import_sample");
    const done = waitFor<unknown>(EVENTS.chatDone, () => true);
    const pending = mockInvoke<unknown>("chat_ask", { question: "What about pricing?", request_id: "r-3" });
    expect(await mockInvoke("chat_stop", { request_id: "r-3" })).toBe(true);
    expect(toDone(await pending).status).toBe("stopped");
    const finished = toDone(await done);
    expect(finished.stopped).toBe(true);
    expect((finished.answer ?? "").length).toBeLessThan("Pricing stays the same for the first 1,000 people. [1]".length);
  });

  it("writes whole-transcript summaries with progress events", async () => {
    await mockInvoke("import_sample");
    const progress = waitFor<{ done: number; total: number }>(EVENTS.chatProgress, (payload) => payload.done === 3);
    const done = waitFor<unknown>(EVENTS.chatDone, () => true);
    await mockInvoke("chat_ask", {
      question: "Summarize Sample interview.",
      transcript_id: "sample-en",
      summary: true,
      request_id: "r-4",
    });
    expect((await progress).total).toBe(3);
    const finished = toDone(await done);
    expect(finished.summary).toBe(true);
    expect(finished.answer).toContain("sample interview");
    expect(finished.label).toBe("AI summary from Qwen3.5-2B on this PC");
  });

  it("keeps several chatbots and never deletes the default one", async () => {
    await mockInvoke("chatbot_save", { id: "chatbot-2", name: "Coach", voice: "coach", starters: ["a", "b", "c", "d", "e"] });
    let bots = await mockInvoke<Array<{ id: string; starters: string[] }>>("chatbot_list");
    expect(bots.map((bot) => bot.id)).toEqual(["ask-my-transcripts", "chatbot-2"]);
    expect(bots[1].starters).toHaveLength(4);
    await mockInvoke("chatbot_delete", { id: "chatbot-2" });
    await mockInvoke("chatbot_delete", { id: "ask-my-transcripts" });
    bots = await mockInvoke<Array<{ id: string; starters: string[] }>>("chatbot_list");
    expect(bots.map((bot) => bot.id)).toEqual(["ask-my-transcripts"]);
  });

  it("creates, renames, shares, fills and deletes libraries; deleting keeps transcripts", async () => {
    await mockInvoke("import_sample");
    const created = await mockInvoke<{ id: string }>("library_create", { name: "Talks" });
    await mockInvoke("library_rename", { id: created.id, name: "Greek talks" });
    await mockInvoke("library_set_shared", { id: created.id, shared: false });
    await mockInvoke("library_add_transcripts", { id: created.id, transcript_ids: ["sample-el"] });
    let libraries = toLibraries(await mockInvoke("library_list"));
    expect(libraries.find((item) => item.id === created.id)).toMatchObject({
      name: "Greek talks",
      shared: false,
      transcript_count: 1,
    });
    await mockInvoke("library_delete", { id: created.id });
    libraries = toLibraries(await mockInvoke("library_list"));
    expect(libraries.some((item) => item.id === created.id)).toBe(false);
    expect(toTranscripts(await mockInvoke("transcript_list"))).toHaveLength(2);
    const all = libraries.find((item) => item.is_default);
    await expect(mockInvoke("library_delete", { id: all?.id })).rejects.toBe("All transcripts can't be deleted.");
  });

  it("connects an assistant, turns on Allow assistants, and logs it", async () => {
    expect(toAssistantsState(await mockInvoke("assistants_decide_client")).allowed).toBe(false);
    const preview = toPreview(await mockInvoke("connect_preview", { client: "codex" }));
    expect(preview.snippet).toContain("startup_timeout_sec = 20");
    expect(preview.snippet).toContain("mutescroll-library");
    expect(preview.method).toBe("file_merge");
    expect(toConnectResult(await mockInvoke("connect_apply", { client: "cursor" })).ok).toBe(true);
    expect(toAssistantsState(await mockInvoke("assistants_decide_client")).allowed).toBe(true);
    const detected = toDetected(await mockInvoke("connect_detect"));
    expect(detected.find((item) => item.id === "cursor")?.connected).toBe(true);
    const log = toConnectionLog(await mockInvoke("connections_log"));
    expect(log[0].client).toBe("cursor");
  });

  it("filters search by creator and shows the whole file after a file merge", async () => {
    await mockInvoke("import_sample");
    const byCreator = toSearchResponse(await mockInvoke("search_query", { query: "kept", creator: "mutescroll" }));
    expect(byCreator.results.length).toBeGreaterThan(0);
    const nobody = toSearchResponse(await mockInvoke("search_query", { query: "kept", creator: "Nobody" }));
    expect(nobody.results).toEqual([]);
    const preview = toPreview(await mockInvoke("connect_preview", { client: "codex" }));
    expect(preview.before).toContain("# My Codex settings");
    expect(preview.after).toContain("# My Codex settings");
    expect(preview.after).toContain("[mcp_servers.mutescroll-library]");
    const cursor = toPreview(await mockInvoke("connect_preview", { client: "cursor" }));
    expect(cursor.method).toBe("deeplink");
    expect(cursor.url).toBeTruthy();
  });

  it("asks before replacing an entry this app did not write", async () => {
    const first = toConnectResult(await mockInvoke("connect_apply", { client: "codex" }));
    expect(first).toMatchObject({ ok: false, needs_confirm: true });
    const second = toConnectResult(await mockInvoke("connect_apply", { client: "codex", replace_existing: true }));
    expect(second.ok).toBe(true);
  });

  it("advances component download progress on this PC", async () => {
    const started = await mockInvoke<{ status: string }>("components_start", { id: "answers" });
    expect(started.status).toBe("downloading");
    const listed = await mockInvoke<Array<{ id: string; status: string; progress?: number | null }>>("components_list");
    const answers = listed.find((item) => item.id === "answers");
    expect(answers?.progress ?? 0).toBeGreaterThan(0);
  });
});
