import { describe, expect, it } from "vitest";
import { copy as en } from "../copy/en";
import { copyEl as el } from "../copy/el";
import { toCitation } from "../ipc/adapters";
import type { ChatbotProfile, Library } from "../ipc/bindings";
import { CORE_TEXT } from "../ipc/core-text";
import { LANGUAGE_CODES } from "../languages";
import { catalogs } from "../copy";
import { localizeDefaultLibrary } from "./library";
import { answerReadiness, moreLines } from "./screens/Ask";
import {
  CORE_DEFAULT_DESCRIPTION,
  CORE_DEFAULT_NAME,
  CORE_DEFAULT_STARTERS,
  DEFAULT_CHATBOT,
  keepCoreDefaults,
  localizeChatbot,
  profileForSave,
  startersFor,
} from "./screens/Chatbot";
import { folderNameFor, headerLine, sourceAddress } from "./screens/Components";
import { runtimeProblemText } from "./screens/Repair";
import { healthFrom } from "./screens/Splash";
import {
  answersStatus,
  applyProgress,
  downloadMeter,
  errorReason,
  nothingMoving,
  rowActions,
  statusText,
  statusTone,
  summarize,
  toComponentRows,
  toProgressEvent,
} from "./shell/components-model";
import { shellCatalogs } from "./shell/strings";

const s = shellCatalogs.en;
const sEl = shellCatalogs.el;
const MB = 1024 * 1024;

const ROWS = toComponentRows([
  { id: "runtime", role: "runtime", status: "ready", total: 31 * MB, received: 31 * MB, url: "https://github.com/x/rt.zip" },
  { id: "embed", role: "embed", status: "paused", total: 296 * MB, received: 100 * MB, source_host: "huggingface.co" },
  { id: "answers", role: "chat", status: "paused", total: 1221 * MB, received: 600 * MB },
]);

describe("download errors in the UI language (R2-03)", () => {
  const failed = (kind: string, error = "Download failed: huggingface.co: the file did not match the pinned hash") =>
    toComponentRows([{ id: "answers", role: "chat", status: "failed", total: 10, error, error_kind: kind }])[0];

  it("writes its own sentence for every kind, in English and Greek", () => {
    for (const kind of ["network", "disk_full", "hash_mismatch", "installed_damaged", "source_failed", "io"]) {
      const row = failed(kind);
      const english = errorReason(row, s, "en");
      const greek = errorReason(row, sEl, "el");
      expect(english, kind).toBeTruthy();
      expect(greek, kind).toBeTruthy();
      expect(greek, kind).not.toMatch(/Download failed|pinned hash/);
    }
    expect(statusText(failed("hash_mismatch"), sEl, "el")).toBe(`Απέτυχε: ${sEl.errHashMismatch}`);
  });

  it("never shows the core's English text in the Greek UI", () => {
    const row = failed("other", "Something odd happened");
    expect(statusText(row, s, "en")).toBe("Failed: Something odd happened");
    expect(statusText(row, sEl, "el")).toBe(sEl.stFailed);
  });

  it("offers the next step: Choose drive for a full disk, Retry otherwise", () => {
    expect(rowActions(failed("disk_full"))).toEqual(["move", "retry"]);
    expect(rowActions(failed("io"))).toEqual(["move", "retry"]);
    expect(rowActions(failed("hash_mismatch"))).toEqual(["retry"]);
  });

  it("keeps the kind on a waiting row from progress events", () => {
    const waiting = applyProgress(ROWS, toProgressEvent({ id: "embed", status: "waiting", received: 1, total: 296 * MB, error: "Offline mode is on.", error_kind: "offline" })!);
    const row = waiting.find((item) => item.id === "embed")!;
    expect(row.errorKind).toBe("offline");
    expect(statusText(row, s, "en")).toBe(s.stOfflineMode);
    expect(rowActions(row)).toEqual(["online", "cancel"]);
  });
});

describe("offline mode and a paused setup (R2-04, R2-11)", () => {
  it("says offline mode is on in the footer", () => {
    expect(answersStatus(ROWS, summarize(ROWS), s, true)?.label).toBe(s.statusOffline);
    expect(answersStatus(ROWS, summarize(ROWS), s, false)?.label).not.toBe(s.statusOffline);
  });

  it("says Paused, not Setting up, when nothing moves", () => {
    expect(nothingMoving(ROWS)).toBe(true);
    expect(headerLine(ROWS, summarize(ROWS), s, "en")).toMatch(/^Paused · /);
    expect(downloadMeter(ROWS, summarize(ROWS), s)).toMatch(/^Paused · \d+%$/);
    const moving = ROWS.map((row) => (row.id === "embed" ? { ...row, status: "downloading" as const } : row));
    expect(nothingMoving(moving)).toBe(false);
    expect(headerLine(moving, summarize(moving), s, "en")).toMatch(/^Setting up · /);
  });

  it("uses ink for downloading and red only for failed", () => {
    expect(statusTone("downloading")).toBe("neutral");
    expect(statusTone("failed")).toBe("error");
  });

  it("copies the real download address and opens each row's own folder", () => {
    expect(sourceAddress(ROWS[0])).toBe("https://github.com/x/rt.zip");
    expect(sourceAddress(ROWS[1])).toBe("https://huggingface.co");
    expect(folderNameFor(ROWS[0])).toBe("runtime");
    expect(folderNameFor(ROWS[2])).toBe("model-files");
  });
});

describe("Ask without an answer model (R2-06)", () => {
  it("names the real state, like Home", () => {
    expect(answerReadiness(summarize(ROWS), ROWS, s, false).title).toBe(s.homeChatbotPaused);
    expect(answerReadiness(summarize(ROWS), ROWS, s, true).title).toBe(s.homeChatbotOffline);
    const failedRows = ROWS.map((row) => (row.role === "chat" ? { ...row, status: "failed" as const } : row));
    expect(answerReadiness(summarize(failedRows), failedRows, s, false).title).toBe(s.homeChatbotFailed);
    const notStarted = ROWS.map((row) => (row.role === "runtime" ? row : { ...row, status: "queued" as const, received: 0 }));
    expect(answerReadiness(summarize(notStarted), notStarted, s, false).title).toBe(s.homeChatbotNeedsDownload);
    const ready = ROWS.map((row) => ({ ...row, status: "ready" as const, received: row.total }));
    expect(answerReadiness(summarize(ready), ready, s, false).title).toBe(s.homeChatbotStarting);
    const small = ready.filter((row) => row.role !== "chat");
    expect(answerReadiness(summarize(small), small, s, true).title).toBe(s.homeChatbotSmallPc);
  });

  it("the mock answers with the core's own sentences", () => {
    expect(CORE_TEXT.noModel.en).not.toMatch(/getting ready/);
    expect(CORE_TEXT.refusal.el).toMatch(/[\u0370-\u03ff]/);
    expect(Object.keys(CORE_TEXT.refusal)).toEqual([...LANGUAGE_CODES]);
  });
});

describe("quoted lines (R2-07)", () => {
  it("keeps the whole window behind Show more", () => {
    const citation = toCitation({
      transcript_id: "tr_1",
      timestamp: "[00:38]",
      quote: "[00:24] a\n[00:38] b\n[00:52] c",
      text: "[00:00] x\n[00:24] a\n[00:38] b\n[00:52] c\n[01:05] d",
      open_url: "mutescroll-desktop://open?transcript=tr_1&t=38",
    })!;
    expect(citation.text.split("\n")).toHaveLength(3);
    expect(citation.timestamp).toBe("00:38");
    expect(moreLines(citation.text, citation.context)).toHaveLength(5);
    expect(moreLines("[00:10] only", undefined)).toEqual([]);
    expect(moreLines("[00:10] a\n[00:20] b", "[00:10] a\n[00:20] b")).toEqual([]);
  });
});

describe("the default chat profile and library in Greek (R2-02, R2-08)", () => {
  it("shows the core's English default in the UI language, with starters from titles", () => {
    const greek = localizeChatbot(DEFAULT_CHATBOT, el, ["Μάθημα 1", "Pricing talk"]);
    expect(greek.name).toBe(el.chatbotDefaultName);
    expect(greek.description).toBe(el.chatbotDefaultDescription);
    expect(greek.starters).toEqual(["Ποια είναι τα κύρια σημεία του «Μάθημα 1»;", "Ποια είναι τα κύρια σημεία του «Pricing talk»;"]);
    expect(startersFor([], en)).toEqual([en.chatbotDefaultStarter1, en.chatbotDefaultStarter2]);
    expect(DEFAULT_CHATBOT.starters).toEqual(CORE_DEFAULT_STARTERS);
  });

  it("keeps what the person edited, and other profiles as they are", () => {
    const edited: ChatbotProfile = { ...DEFAULT_CHATBOT, name: "My helper", starters: ["Own question?"] };
    const shown = localizeChatbot(edited, el, ["Μάθημα 1"]);
    expect(shown.name).toBe("My helper");
    expect(shown.starters).toEqual(["Own question?"]);
    const other: ChatbotProfile = { ...DEFAULT_CHATBOT, id: "chatbot-2", name: "Ask my transcripts" };
    expect(localizeChatbot(other, el, []).name).toBe("Ask my transcripts");
  });

  it.each(LANGUAGE_CODES)("saves only what the person changed, so the rest follows the language (%s)", (code) => {
    const shown = localizeChatbot(DEFAULT_CHATBOT, catalogs[code], ["Μάθημα 1", "Pricing talk"]);
    // The editor pads the starters to four fields.
    const save = (profile: ChatbotProfile, starters: string[]) =>
      keepCoreDefaults(profileForSave(profile, [...starters, ""]), shown);
    expect(save({ ...shown, length: "short" }, shown.starters)).toMatchObject({
      name: CORE_DEFAULT_NAME,
      description: CORE_DEFAULT_DESCRIPTION,
      starters: CORE_DEFAULT_STARTERS,
      length: "short",
    });
    const renamed = save({ ...shown, name: "My helper" }, ["Own question?", ...shown.starters.slice(1)]);
    expect(renamed.name).toBe("My helper");
    expect(renamed.description).toBe(CORE_DEFAULT_DESCRIPTION);
    expect(renamed.starters).toEqual(["Own question?", shown.starters[1]]);
    const other: ChatbotProfile = { ...shown, id: "chatbot-2" };
    expect(keepCoreDefaults(other, shown)).toBe(other);
  });

  it("names the built-in library in Greek until it is renamed", () => {
    const libraries = [
      { id: "lib_all", name: "All transcripts", is_default: true },
      { id: "lib_k", name: "Kitchen", is_default: false },
    ] as Library[];
    const shown = localizeDefaultLibrary(libraries, el);
    expect(shown[0].name).toBe(el.librariesAllTranscripts);
    expect(shown[1].name).toBe("Kitchen");
  });
});

describe("runtime problems in the UI language (R3-M3)", () => {
  it("Repair writes the runtime's problem in Greek from its kind", () => {
    const health = healthFrom(true, {
      embed: "ready",
      chat: "failed",
      message: "Not enough free memory to load the answer model right now. Close some apps and try again; search keeps working.",
      message_kind: "low_memory",
    });
    expect(health.healthy).toBe(false);
    expect(health.kind).toBe("low_memory");
    // The copy catalog's sentence for the kind, with its next step (group SH, wave 3).
    expect(runtimeProblemText(health.message, health.kind ?? null, sEl, "el")).toBe(el.k_runtime_low_memory);
    expect(runtimeProblemText(null, "missing_vc_runtime", s, "en")).toBe(en.k_runtime_missing_vc_runtime);
    expect(runtimeProblemText("Something new", "other", sEl, "el")).toBeNull();
    expect(runtimeProblemText("Something new", "other", s, "en")).toBe("Something new");
  });
});
