import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { LANGUAGES, type Language } from "../../languages";
import {
  answersStatus,
  canRemove,
  isResumable,
  nothingMoving,
  rowActions,
  setupStarted,
  statusText,
  summarize,
  toComponentRows,
} from "../shell/components-model";
import { shellCatalogs } from "../shell/strings";
import { modelOptions } from "./Advanced";
import { answerReadiness } from "./Ask";
import { headerLine } from "./Components";
import { chatbotReadiness } from "./Home";
import { openLabel } from "./Onboarding";
import { REPAIR_ACTIONS } from "./Repair";
import { isSettingsSection, proxyPatch, SECTIONS, validProxy } from "./Settings";
import { healthFrom, verifyResultHealthy } from "./Splash";

const en = shellCatalogs.en;
const MB = 1024 * 1024;

const ROWS = toComponentRows([
  { id: "search", role: "search", status: "ready", total: 1, received: 1 },
  { id: "llama", role: "runtime", status: "ready", total: 40 * MB, received: 40 * MB },
  { id: "embed", role: "embed", status: "queued", total: 310 * MB, received: 0 },
  { id: "qwen3.5-2b", role: "chat", status: "queued", total: 1300 * MB, received: 0, model_name: "Qwen3.5-2B" },
]);

describe("health splash", () => {
  it("reads repair results from Rust and from older mocks", () => {
    expect(verifyResultHealthy(true)).toBe(true);
    expect(verifyResultHealthy(false)).toBe(false);
    expect(verifyResultHealthy({ ok: false })).toBe(false);
    expect(verifyResultHealthy({ ok: true })).toBe(true);
  });

  it("opens Repair when settings do not answer or the engine failed", () => {
    expect(healthFrom(true, undefined)).toEqual({ healthy: true, message: null });
    expect(healthFrom(false, undefined).healthy).toBe(false);
    expect(healthFrom(true, { embed: "ready", chat: "failed", message: "Windows blocked it." })).toEqual({
      healthy: false,
      message: "Windows blocked it.",
      kind: null,
    });
    expect(healthFrom(true, { embed: "waiting", chat: "waiting" }).healthy).toBe(true);
  });

  it("opens Repair with the safe-mode banner when the core reports safe mode", () => {
    expect(healthFrom(true, { embed: "ready", chat: "stopped" }, { theme: "system", safe_mode: true })).toEqual({
      healthy: false,
      message: null,
      safeMode: true,
    });
    expect(healthFrom(true, { embed: "ready", safe_mode: true }).safeMode).toBe(true);
    expect(healthFrom(true, { embed: "ready" }, { safe_mode: false }).healthy).toBe(true);
  });
});

describe("Home and Components lines", () => {
  it("says what the chatbot is waiting for", () => {
    expect(chatbotReadiness(summarize(ROWS), true, en)?.title).toBe(en.homeChatbotNeedsDownload);
    expect(chatbotReadiness(summarize(ROWS), false, en)).toBeNull();
    const downloading = ROWS.map((row) =>
      row.role === "chat" ? { ...row, status: "downloading" as const, progress: 62 } : row,
    );
    expect(chatbotReadiness(summarize(downloading), true, en)?.title).toBe(
      "Answers are getting ready · 62%. You can search now.",
    );
    const checking = ROWS.map((row) =>
      row.role === "chat" ? { ...row, status: "verifying" as const, received: row.total, progress: 100 } : row,
    );
    expect(chatbotReadiness(summarize(checking), true, en)?.title).toBe(en.homeChatbotVerifying);
    const ready = ROWS.map((row) => ({ ...row, status: "ready" as const, received: row.total }));
    expect(chatbotReadiness(summarize(ready), true, en)?.title).toBe("Answers are ready.");
  });

  it("writes the download header without a time until one is measured", () => {
    expect(headerLine(ROWS, summarize(ROWS), en, "en")).toBe("Search works now; chat after a 1.6 GB download.");
    const moving = ROWS.map((row) =>
      row.role === "embed" ? { ...row, status: "downloading" as const, received: 155 * MB, speedBps: 10 * MB } : row,
    );
    expect(headerLine(moving, summarize(moving), en, "en")).toMatch(/^Setting up · .+ of .+ GB$/);
    const timed = moving.map((row) => (row.role === "embed" ? { ...row, etaSecs: 16 } : row));
    expect(headerLine(timed, summarize(timed), en, "en")).toMatch(/^Setting up · .+ · about \d+ min left$/);
  });

  it("does not promise answers to a search-only setup while meaning search downloads", () => {
    const setup = (chatInQueue: boolean, embed: Record<string, unknown> = { status: "downloading" }) =>
      toComponentRows([
        { id: "runtime", role: "runtime", status: "ready", total: 40 * MB, received: 40 * MB, in_queue: false },
        { id: "embed", role: "embed", total: 310 * MB, received: 90 * MB, in_queue: true, ...embed },
        { id: "answers", role: "chat", status: "queued", total: 1300 * MB, received: 0, in_queue: chatInQueue },
      ]);
    const title = (rows: typeof ROWS) => chatbotReadiness(summarize(rows), true, en)?.title;
    expect(title(setup(false))).toBe(en.homeChatbotNeedsDownload);
    expect(title(setup(false, { status: "waiting", error_kind: "metered" }))).toBe(en.homeChatbotNeedsDownload);
    // Asked for and waiting its turn: they are on the way.
    expect(title(setup(true))).toBe("Answers are getting ready · 0%. You can search now.");
  });

  it("never speaks of a download for answers on a PC with too little memory for them", () => {
    const small = ROWS.filter((row) => row.role !== "chat");
    const summary = summarize(small);
    expect(summary.answersPossible).toBe(false);
    expect(summary.answersAsked).toBe(false);
    expect(chatbotReadiness(summary, true, en)?.title).toBe(en.homeChatbotSmallPc);
    expect(headerLine(small, summary, en, "en")).toBe("Search works now; meaning search after a 310 MB download.");
    // An answer model that is on the disk anyway does not make answers ready.
    const left = ROWS.map((row) => ({
      ...row,
      status: "ready" as const,
      received: row.total,
      errorKind: row.role === "chat" ? ("pc_too_small" as const) : null,
    }));
    expect(summarize(left).chatReady).toBe(false);
    expect(chatbotReadiness(summarize(left), true, en)?.title).toBe(en.homeChatbotSmallPc);
    const row = left.find((item) => item.role === "chat")!;
    expect(statusText(row, en, "en")).toBe(en.stPcTooSmall);
    expect(rowActions(row)).toEqual([]);
    expect(canRemove(row)).toBe(true);
    // A half-downloaded one is not finished, not waited for and not counted.
    const half = left.map((item) =>
      item.role === "chat" ? { ...item, status: "paused" as const, received: 9 * MB } : item,
    );
    const rest = summarize(half);
    expect(half.some(isResumable)).toBe(false);
    expect([setupStarted(half), nothingMoving(half), rest.anyPaused, rest.allReady]).toEqual([false, false, false, true]);
    expect(answersStatus(half, rest, en)?.label).toBe(en.statusSearchReady);
    expect(modelOptions(left, en)).toEqual(modelOptions([], en));
    // Nothing loaded yet says nothing about the PC.
    expect(summarize([]).answersPossible).toBe(true);
  });

  it("does not promise answers while only the ranking model downloads", () => {
    const rerank = (status: string, error_kind?: string) =>
      toComponentRows([{ id: "rerank", role: "rerank", status, error_kind, total: 157 * MB, received: 9 * MB }]);
    const title = (rows: typeof ROWS) => chatbotReadiness(summarize(rows), true, en)?.title;
    // Answers were never asked for.
    expect(title([...ROWS, ...rerank("downloading")])).toBe(en.homeChatbotNeedsDownload);
    expect(title([...ROWS, ...rerank("waiting", "metered")])).toBe(en.homeChatbotNeedsDownload);
    // The answer model failed and the queue went on to the ranking model.
    const failed = ROWS.map((row) => (row.role === "chat" ? { ...row, status: "failed" as const } : row));
    expect(title([...failed, ...rerank("downloading")])).toBe(en.homeChatbotFailed);
  });

  it("tells a person who chose search only, and is offline, nothing about a waiting download", () => {
    const rows = ROWS.map((row) => (row.role === "chat" ? { ...row, untouched: true } : row));
    expect(summarize(rows).answersAsked).toBe(false);
    expect(answerReadiness(summarize(rows), rows, en, true).title).toBe(en.homeChatbotNeedsDownload);
    expect(answerReadiness(summarize(ROWS), ROWS, en, true).title).toBe(en.homeChatbotOffline);
  });

  it("says search and answers are ready when only the ranking model is not on this PC", () => {
    const [rerank] = toComponentRows([{ id: "rerank", role: "rerank", status: "queued", total: 157 * MB, received: 0 }]);
    expect(headerLine([...ROWS, rerank], summarize([...ROWS, rerank]), en, "en")).toBe(
      "Search works now; chat after a 1.6 GB download.",
    );
    const rows = [...ROWS.map((row) => ({ ...row, status: "ready" as const, received: row.total })), rerank];
    expect(headerLine(rows, summarize(rows), en, "en")).toBe(en.obAllReady);
  });
});

describe("Advanced model choice", () => {
  it("offers only the answer models the manifest lists (no larger one until it ships)", () => {
    const options = modelOptions(ROWS, en);
    expect(options.map((option) => option.value)).toEqual(["starter"]);
    expect(options[0].label).toBe("Starter model (recommended) · Qwen3.5-2B");
  });

  it("lists every answer model by id when there are several", () => {
    const rows = [
      ...ROWS,
      ...toComponentRows([{ id: "qwen3.5-4b", role: "chat", status: "queued", total: 2700 * MB, model_name: "Qwen3.5-4B" }]),
    ];
    const options = modelOptions(rows, en);
    expect(options.map((option) => option.value)).toEqual(["starter", "qwen3.5-4b"]);
    expect(options[1].label).toBe("Qwen3.5-4B (not downloaded yet)");
  });
});

describe("Settings proxy", () => {
  it("accepts what settings_set accepts", () => {
    expect(validProxy("")).toBe(true);
    expect(validProxy("http://proxy.example:8080")).toBe(true);
    expect(validProxy("socks5://127.0.0.1:1080")).toBe(true);
    expect(validProxy("proxy.example:8080")).toBe(false);
    expect(validProxy("http://user:secret@proxy.example:8080")).toBe(false);
    expect(validProxy("http://proxy.example:8080/path")).toBe(false);
    expect(validProxy("ftp://proxy.example")).toBe(false);
    expect(proxyPatch(" http://proxy.example:8080 ")).toEqual({
      proxy_mode: "manual",
      proxy_url: "http://proxy.example:8080",
    });
    expect(proxyPatch("")).toEqual({ proxy_mode: "system", proxy_url: "" });
  });
});

describe("Repair", () => {
  it("asks before resetting settings or restoring a backup", () => {
    const confirmed = REPAIR_ACTIONS.filter((action) => action.confirm).map((action) => action.command);
    expect(confirmed).toEqual(["repair_restore_backup", "repair_reset_settings"]);
    expect(REPAIR_ACTIONS.map((action) => action.command)).toContain("repair_safe_mode");
  });

  const core = readFileSync(fileURLToPath(new URL("../../../../src-tauri/src/commands/repair.rs", import.meta.url)), "utf8");
  const reset = /pub fn repair_reset_settings\b[\s\S]*?\n}/.exec(core)?.[0] ?? "";
  /** "Language" in each language. */
  const word: Record<Language, RegExp> = {
    en: /language/i,
    el: /γλώσσα/i,
    es: /idioma/i,
    de: /sprache/i,
    fr: /langue/i,
    pt: /idioma/i,
  };

  it.each(LANGUAGES)("says in $englishName that resetting settings keeps the language, as the core does", ({ code }) => {
    expect(reset).toContain("language: current.language,");
    expect(reset).not.toMatch(/\b(theme|model): current\./);
    const [resets, stays, ...more] = shellCatalogs[code].repResetBody.split(/(?<=\.) /);
    expect(resets).not.toMatch(word[code]);
    expect(stays).toMatch(word[code]);
    expect(more).toEqual([]);
  });
});

describe("Onboarding: Ask your library", () => {
  it("opens timed passages at the second and untimed ones at the line", () => {
    expect(openLabel("12:34", 754000, en)).toBe("Open at 12:34");
    expect(openLabel("00:04", null, en)).toBe("Open at 00:04");
    expect(openLabel("¶ 12, no timestamp", null, en)).toBe("Show line");
    expect(openLabel("12:34", 754000, shellCatalogs.el)).toBe("Άνοιγμα στο 12:34");
  });
});

describe("Settings sections", () => {
  it("lists every section of 6.8 once, with Advanced holding model selection", () => {
    expect(SECTIONS).toEqual(["general", "updates", "answers", "storage", "network", "privacy", "help", "advanced", "about"]);
    expect(new Set(SECTIONS).size).toBe(SECTIONS.length);
    expect(isSettingsSection("advanced")).toBe(true);
    expect(isSettingsSection("models")).toBe(false);
    expect(isSettingsSection(null)).toBe(false);
  });
});
