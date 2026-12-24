/**
 * Integration group G3 (24 Dec): the UI side of the requests the Rust lanes could not make in
 * files they did not own. Rust payload shapes come from `crates/msd-types/src/api.rs`,
 * `src-tauri/src/commands/{chat,connect,assistants,settings,backup}.rs`.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { copy } from "../copy/en";
import { copyEl } from "../copy/el";
import {
  citedSources,
  toDone,
  toPendingClient,
  toRestoreOutcome,
  toSettingsView,
} from "../ipc/adapters";
import type { Citation, Library } from "../ipc/bindings";
import { applySettingsPatch, mockInvoke, resetMock } from "../ipc/mock";
import { afterRequest, nextPrompt } from "./AssistantPrompt";
import { safeModeText } from "./SafeModeBanner";
import { answerLanguageNote, applyDone, isTruncated, visibleBadges, type Turn } from "./screens/Ask";
import { clientStatus } from "./screens/Connect";
import { actionScope, restoreSummary } from "./screens/Libraries";
import { downloadLimitOptions, downloadLimitPatch } from "./screens/Settings";
import { resolveOnboarding } from "./shell/navigation";

/** The preview mock keeps its state in localStorage; the tests give it an in-memory one. */
function memoryStorage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() {
      return items.size;
    },
    clear: () => items.clear(),
    getItem: (key) => items.get(key) ?? null,
    key: (index) => [...items.keys()][index] ?? null,
    removeItem: (key) => void items.delete(key),
    setItem: (key, value) => void items.set(key, String(value)),
  };
}

beforeEach(() => {
  vi.stubGlobal("window", { localStorage: memoryStorage() });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const source = (n: number, text: string): Record<string, unknown> => ({
  n,
  chunk_id: `c${n}`,
  transcript_id: "t1",
  title: "Sample interview",
  start_ms: n * 60_000,
  end_ms: n * 60_000 + 4000,
  timestamp: `[0${n}:00]`,
  text,
  quote: text,
  open_url: `mutescroll-desktop://open?transcript=t1&t=${n * 60}`,
});

/** Lane L3's `chat://done` as `ChatDone::finish_fields` sends it. */
function rustDone(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  const sources = [source(1, "first"), source(2, "second"), source(3, "third")];
  return {
    request_id: "r1",
    kind: "answer",
    status: "answered",
    text: "Second, then first. [2] [1]",
    conversation_id: "conv-7",
    chatbot_id: "coach",
    sources,
    cited: [2, 1],
    closest: [],
    candidates: [],
    label: "AI answer from Qwen3.5-2B on this PC",
    model: "Qwen3.5-2B",
    confidence: "high",
    low_confidence: false,
    badges: [{ kind: "truncated", detail: "Η απάντηση έφτασε το όριο μήκους.", value: null }],
    language: "el",
    error: null,
    answer: "Second, then first. [2] [1]",
    citations: [sources[1], sources[0]],
    refused: false,
    stopped: false,
    summary: false,
    flags: ["Η απάντηση έφτασε το όριο μήκους."],
    ...overrides,
  };
}

const base: Turn = {
  key: "r1",
  question: "Q",
  answer: "",
  citations: [],
  label: null,
  confidence: null,
  refused: false,
  stopped: false,
  summary: false,
  flags: [],
  status: "streaming",
  error: null,
  progress: null,
  closest: [],
};

describe("Ask: the ChatDone fields", () => {
  it("reads kind, text, sources, cited, language, model and chatbot_id", () => {
    const done = toDone(rustDone());
    expect(done).toMatchObject({
      kind: "answer",
      text: "Second, then first. [2] [1]",
      cited: [2, 1],
      language: "el",
      model: "Qwen3.5-2B",
      chatbot_id: "coach",
      conversation_id: "conv-7",
    });
    expect(done.sources?.map((item) => item.n)).toEqual([1, 2, 3]);
    expect(done.citations.map((item) => item.n)).toEqual([2, 1]);
  });

  it("orders citations by `cited` when only the core fields arrive", () => {
    const done = toDone(rustDone({ citations: undefined, answer: undefined }));
    expect(done.answer).toBe("Second, then first. [2] [1]");
    expect(done.citations.map((item) => item.n)).toEqual([2, 1]);
    expect(toDone(rustDone({ citations: undefined, cited: [] })).citations).toHaveLength(3);
    expect(toDone(rustDone({ citations: undefined, status: "refused" })).citations).toEqual([]);
    const all: Citation[] = [1, 2].map((n) => ({ n, transcript_id: "t", timestamp: "", text: String(n) }));
    expect(citedSources(all, [2, 9]).map((item) => item.n)).toEqual([2]);
  });

  it("keeps the conversation, the chatbot, the language and the summary kind on the turn", () => {
    const turn = applyDone(base, toDone(rustDone()), copy);
    expect(turn).toMatchObject({ conversationId: "conv-7", chatbotId: "coach", language: "el", model: "Qwen3.5-2B" });
    const summary = applyDone(base, toDone(rustDone({ kind: "summary", summary: undefined })), copy);
    expect(summary.summary).toBe(true);
    const unlabeled = applyDone(base, toDone(rustDone({ label: "" })), copy);
    expect(unlabeled.label).toBe("AI answer from Qwen3.5-2B on this PC");
  });

  it("shows the length-limit badge on its own line, not as a warning", () => {
    const turn = applyDone(base, toDone(rustDone()), copy);
    expect(isTruncated(turn)).toBe(true);
    expect(visibleBadges(turn)).toEqual([]);
    const other = applyDone(
      base,
      toDone(rustDone({ badges: [{ kind: "missing_source", detail: "[4] is not a source.", value: "4" }], flags: undefined })),
      copy,
    );
    expect(isTruncated(other)).toBe(false);
    expect(visibleBadges(other)).toEqual(["[4] is not a source."]);
  });

  it("says the answer's language only when it is not the UI language", () => {
    const turn = applyDone(base, toDone(rustDone()), copy);
    expect(answerLanguageNote(turn, "en", copy)).toBe("Answer in Greek");
    expect(answerLanguageNote(turn, "el", copyEl)).toBeNull();
    expect(answerLanguageNote({ ...turn, language: "en" }, "el", copyEl)).toBe("Απάντηση στα αγγλικά");
    expect(answerLanguageNote({ ...turn, language: null }, "en", copy)).toBeNull();
  });
});

describe("Ask: follow-ups keep their conversation (browser preview)", () => {
  beforeEach(() => resetMock());

  it("answers a follow-up in the conversation chat://done named", async () => {
    await mockInvoke("import_sample");
    const first = toDone(await mockInvoke("chat_ask", { question: "Where is it said?", request_id: "a1", conversation_id: null }));
    expect(first.conversation_id).toBeTruthy();
    const second = toDone(
      await mockInvoke("chat_ask", { question: "And pricing?", request_id: "a2", conversation_id: first.conversation_id }),
    );
    expect(second.conversation_id).toBe(first.conversation_id);
    const messages = await mockInvoke<unknown[]>("chat_get", { conversation_id: first.conversation_id });
    expect(messages.length).toBe(4);
  });

  it("marks an answer that hit the length limit", async () => {
    await mockInvoke("import_sample");
    const done = toDone(await mockInvoke("chat_ask", { question: "Tell me everything that was said", request_id: "a3" }));
    expect(done.badges?.map((badge) => badge.kind)).toEqual(["truncated"]);
  });
});

describe("Connect: needs repair and the waiting assistants", () => {
  it("puts a broken entry before connected", () => {
    expect(clientStatus({ found: true, connected: true, needsRepair: true })).toBe("repair");
    expect(clientStatus({ found: true, connected: true, needsRepair: false })).toBe("connected");
    expect(clientStatus({ found: true, connected: false, needsRepair: false })).toBe("found");
    expect(clientStatus({ found: false, connected: false, needsRepair: false })).toBe("missing");
  });

  it("reads the assistants://pending payload (the client name)", () => {
    expect(toPendingClient("Claude Code")).toBe("Claude Code");
    expect(toPendingClient({ client: "Zed" })).toBe("Zed");
    expect(toPendingClient("  ")).toBeNull();
    expect(toPendingClient(42)).toBeNull();
  });

  it("asks about one assistant at a time and asks again after a new request", () => {
    expect(nextPrompt(["Zed", "Cline"], [])).toBe("Zed");
    expect(nextPrompt(["Zed", "Cline"], ["Zed"])).toBe("Cline");
    expect(nextPrompt(["Zed"], ["Zed"])).toBeNull();
    expect(afterRequest(["Zed", "Cline"], "Zed")).toEqual(["Cline"]);
  });

  it("answers in the browser preview and drops the client from the waiting list", async () => {
    resetMock();
    window.localStorage.setItem("ms_mock_pending", JSON.stringify(["Zed"]));
    const state = await mockInvoke<{ pending: string[]; clients: Record<string, boolean> }>("assistants_decide_client", {
      client: "Zed",
      allow: false,
    });
    expect(state.pending).toEqual([]);
    expect(state.clients.Zed).toBe(false);
  });

  it("reports needs_repair in the preview until Connect runs again", async () => {
    resetMock();
    window.localStorage.setItem("ms_mock_needs_repair", JSON.stringify(["cursor"]));
    const before = await mockInvoke<Array<{ id: string; needs_repair: boolean }>>("connect_detect");
    expect(before.find((item) => item.id === "cursor")?.needs_repair).toBe(true);
    await mockInvoke("connect_apply", { client: "cursor" });
    const after = await mockInvoke<Array<{ id: string; needs_repair: boolean }>>("connect_detect");
    expect(after.find((item) => item.id === "cursor")?.needs_repair).toBe(false);
  });
});

describe("Home and Settings: safe mode, restore counts", () => {
  it("uses the core's banner in its language, the UI's own sentence otherwise", () => {
    const view = toSettingsView({ language: "el", safe_mode: true, safe_mode_banner: "Ασφαλής λειτουργία." });
    expect(safeModeText(view, "el", copyEl)).toBe("Ασφαλής λειτουργία.");
    expect(safeModeText(view, "en", copy)).toBe(copy.safeModeFallback);
    expect(safeModeText(toSettingsView({ safe_mode: false, safe_mode_banner: "x" }), "en", copy)).toBeNull();
    expect(safeModeText(null, "en", copy)).toBeNull();
  });

  it("says how many libraries, transcripts and titles a restore brought back", () => {
    const outcome = toRestoreOutcome({
      cancelled: false,
      transcripts: 12,
      imported: 0,
      failed: ["a.txt"],
      catalog_restored: true,
      libraries: 1,
      titles: 2,
    });
    expect(outcome).toMatchObject({ ok: true, libraries: 1, transcripts: 12, titles: 2 });
    expect(restoreSummary(outcome, copy)).toEqual([
      "1 library brought back.",
      "12 transcripts brought back.",
      "2 renamed titles brought back.",
      "Files in the backup that could not be added: 1.",
    ]);
    expect(restoreSummary(toRestoreOutcome({ cancelled: true }), copy)).toEqual([]);
    // Before lane L5's field: only what the core sent.
    expect(restoreSummary(toRestoreOutcome({ cancelled: false, transcripts: 1 }), copyEl)).toEqual([
      "Επανήλθε 1 απομαγνητοφώνηση.",
    ]);
  });
});

describe("Settings: download limit, offline, onboarding (optional until lane G2 lands)", () => {
  it("leaves the fields undefined when the core does not send them yet", () => {
    expect(toSettingsView({ theme: "system", model: "starter" })).toMatchObject({
      downloadLimitBps: undefined,
      offline: undefined,
      onboarded: undefined,
      onboardingStep: undefined,
    });
    expect(toSettingsView({ download_limit_bps: 2_097_152, offline: true, onboarded: true, onboarding_step: 1 })).toMatchObject({
      downloadLimitBps: 2_097_152,
      offline: true,
      onboarded: true,
      onboardingStep: 1,
    });
    expect(toSettingsView({ download_limit_bps: 0 }).downloadLimitBps).toBeNull();
    expect(toSettingsView({ download_limit_bps: null }).downloadLimitBps).toBeNull();
  });

  it("offers Off / 1 / 2 / 5 / 10 MB/s and keeps a stored value that is not a step", () => {
    expect(downloadLimitOptions(null, copy).map((item) => item.label)).toEqual(["No limit", "1 MB/s", "2 MB/s", "5 MB/s", "10 MB/s"]);
    expect(downloadLimitOptions(3 * 1024 * 1024, copy).map((item) => item.label)).toContain("3 MB/s");
    expect(downloadLimitPatch("0")).toEqual({ download_limit_bps: 0 });
    expect(downloadLimitPatch(String(5 * 1024 * 1024))).toEqual({ download_limit_bps: 5_242_880 });
  });

  it("stores the fields in the browser preview like settings_set", () => {
    resetMock();
    let next = applySettingsPatch(
      { theme: "system", model: "starter" },
      { download_limit_bps: 1_048_576, offline: true, onboarded: true, onboarding_step: 7, theme: "neon" },
    );
    expect(next).toMatchObject({ theme: "system", download_limit_bps: 1_048_576, offline: true, onboarded: true, onboarding_step: 2 });
    next = applySettingsPatch(next, { download_limit_bps: 0 });
    expect(next.download_limit_bps).toBeNull();
  });

  it("resumes onboarding from the core when the WebView profile lost it", () => {
    expect(resolveOnboarding({ onboarded: false, step: null }, { onboarded: true })).toEqual({ onboarded: true, step: null });
    expect(resolveOnboarding({ onboarded: true, step: null }, null)).toEqual({ onboarded: true, step: null });
    expect(resolveOnboarding({ onboarded: false, step: null }, { onboarded: false, onboardingStep: 2 })).toEqual({
      onboarded: false,
      step: 2,
    });
    expect(resolveOnboarding({ onboarded: false, step: 1 }, { onboardingStep: 2 })).toEqual({ onboarded: false, step: 1 });
    expect(resolveOnboarding({ onboarded: false, step: null }, {})).toEqual({ onboarded: false, step: null });
  });
});

describe("Libraries: search and chat with one library", () => {
  it("scopes to the library, and to every library for All transcripts", () => {
    const mine: Library = { id: "lib_1", name: "Talks", shared: false };
    const all: Library = { id: "lib_all", name: "All transcripts", shared: true, is_default: true };
    expect(actionScope(mine)).toBe("lib_1");
    expect(actionScope(all)).toBeNull();
    expect(actionScope(null)).toBeNull();
  });
});
