// Wave-3 review fixes (UX3-*): the blocked-version banner, metered status lines, Repair outcome
// names, the integrity date, and the near-duplicate rows and counts.
import { describe, expect, it } from "vitest";
import { catalogs, fill } from "../copy";
import type { ImportItem, ImportReport, UpdateStatus } from "../ipc/bindings";
import { backupDate, integrityText, moveResultText } from "./AppNotices";
import { answeredCounts, importRow, pendingDuplicates, qaLabel } from "./NearDuplicates";
import { connectHow, connectMessage } from "./screens/Connect";
import { chatbotReadiness } from "./screens/Home";
import { removedNames, repairOutcomeText } from "./screens/Repair";
import { answersStatus, summarize, toComponentRows } from "./shell/components-model";
import { shellCatalogs } from "./shell/strings";
import { blockedBody, blockedStep } from "./Updates";

const en = catalogs.en;
const el = catalogs.el;
const MB = 1024 * 1024;

function status(patch: Partial<UpdateStatus>): UpdateStatus {
  return {
    enabled: true,
    off_reason: null,
    state: "idle",
    current_version: "0.1.0",
    last_check_at: null,
    version: null,
    notes_url: null,
    progress: null,
    blocked: true,
    error_kind: null,
    waits_for: null,
    previous_version: null,
    ...patch,
  };
}

describe("a blocked version's banner names a step that exists (UX3-03)", () => {
  it("offers Install now only once the fixed version is downloaded", () => {
    expect(blockedStep(status({ state: "ready", version: "0.2.0" }))).toBe("install");
    expect(blockedBody(status({ state: "ready", version: "0.2.0" }), en)).toBe(en.updBannerBlockedBody);
  });

  it("shows the download while it runs, Check now when checks may run, else the releases page", () => {
    expect(blockedStep(status({ state: "downloading", version: "0.2.0" }))).toBe("wait");
    expect(blockedBody(status({ state: "downloading", version: "0.2.0" }), en)).toBe(
      fill(en.k_updateState_downloading, { version: "0.2.0" }),
    );
    for (const state of ["idle", "up_to_date", "not_yet", "held", "error"]) {
      expect(blockedStep(status({ state }))).toBe("check");
    }
    expect(blockedStep(status({ off_reason: "switched_off" }))).toBe("check");
    expect(blockedBody(status({}), el)).toBe(el.updBannerBlockedCheck);
    for (const off_reason of ["offline", "safe_mode", "unsigned_build"]) {
      expect(blockedStep(status({ off_reason }))).toBe("releases");
    }
    expect(blockedBody(status({ off_reason: "offline" }), en)).toBe(en.updBannerBlockedReleases);
    expect(en.updBannerBlockedCheck).not.toMatch(/Install now/);
  });
});

describe("a metered connection is not 'waiting for internet' (UX3-02)", () => {
  const rows = toComponentRows([
    { id: "llama", role: "runtime", status: "waiting", total: 40 * MB, received: 0, error_kind: "metered" },
    { id: "embed", role: "embed", status: "waiting", total: 310 * MB, received: 0, error_kind: "metered" },
    { id: "answers", role: "chat", status: "waiting", total: 1300 * MB, received: 0, error_kind: "metered" },
  ]);
  it("says so in the footer and on Home, in both languages", () => {
    const summary = summarize(rows);
    expect(summary.anyMetered).toBe(true);
    expect(answersStatus(rows, summary, shellCatalogs.en)?.label).toBe(shellCatalogs.en.statusMetered);
    expect(answersStatus(rows, summary, shellCatalogs.el)?.label).toBe(shellCatalogs.el.statusMetered);
    expect(chatbotReadiness(summary, true, shellCatalogs.en)?.title).toBe(shellCatalogs.en.homeChatbotMetered);
    const offline = toComponentRows([
      { id: "answers", role: "chat", status: "waiting", total: 1300 * MB, received: 0, error_kind: "network" },
    ]);
    expect(answersStatus(offline, summarize(offline), shellCatalogs.en)?.label).toBe(shellCatalogs.en.statusWaiting);
  });

  it("asks once, without repeating the title", () => {
    expect(en.meteredBody).not.toContain(en.meteredTitle);
    expect(el.meteredBody).not.toContain(el.meteredTitle);
  });
});

describe("Repair outcomes in the UI language (UX3-06, UX3-12)", () => {
  it("names removed models by role, never by the manifest's English names", () => {
    const removed = { ok: true, detail: "embed,chat", roles: ["embed", "chat"], bytes: 1_700_000_000 };
    expect(removedNames(removed, "el")).toBe(`${shellCatalogs.el.roleEmbed}, ${shellCatalogs.el.roleChat}`);
    expect(removedNames({ ok: true, detail: "embed,chat" }, "en")).toBe("Meaning search, Answer model · starter");
    const text = repairOutcomeText("repair_remove_models", removed, el, "el")?.text ?? "";
    expect(text).toContain("Αναζήτηση βάσει νοήματος");
    expect(text).not.toMatch(/Meaning search|Answer model/);
  });

  it("counts one old file in the singular", () => {
    const one = moveResultText({ ok: true, kind: null, from: "C:\\a", to: "D:\\b", files: 2, bytes: 3, left_behind: 1, at: 1 }, en);
    expect(one.body).toBe(fill(en.repMovedDataLeftOne, { count: 1 }));
    const many = moveResultText({ ok: true, kind: null, from: "C:\\a", to: "D:\\b", files: 2, bytes: 3, left_behind: 3, at: 1 }, en);
    expect(many.body).toBe(fill(en.repMovedDataLeft, { count: 3 }));
    expect(en.repMoveDataBody).not.toContain("D:.");
  });
});

describe("the integrity notice dates the backup with Intl (UX3-08)", () => {
  it("writes a long date in each language", () => {
    expect(backupDate("2026-12-20", "en")).toBe("20 December 2026");
    expect(backupDate("2026-12-20", "el")).toBe("20 Δεκεμβρίου 2026");
    expect(backupDate(null, "en")).toBe("?");
    const notice = { kind: "catalog_restored", backup_date: "2026-12-20" };
    expect(integrityText(notice, el)).toContain("20 Δεκεμβρίου 2026");
    expect(integrityText(notice, en)).not.toContain("2026-12-20");
  });
});

describe("near-duplicate rows say what happened (UX3-14)", () => {
  const item: ImportItem = {
    file: "copy.txt",
    outcome: "added",
    passages: 1,
    transcript: { id: "t-new", title: "Pricing interview copy", language: "en" },
    near_duplicate: { transcript_id: "t-old", title: "Pricing interview", similarity: 0.9 },
  } as ImportItem;
  const report: ImportReport = { items: [item] };

  it("shows the question in words, then the answer", () => {
    expect(pendingDuplicates([item], new Set())).toHaveLength(1);
    const waiting = importRow(item, en, {});
    expect(waiting.variant).toBe("warning");
    expect(waiting.description).toContain("Looks like “Pricing interview”");
    const merged = importRow(item, en, { "t-new": { ok: true, text: "x", merged: "Pricing interview" } });
    expect(merged.variant).toBe("success");
    expect(merged.description).toBe("Merged into “Pricing interview”");
    expect(qaLabel(item, el, { ok: true, text: "x", kept: true })).toBe(el.qaKeptBoth);
    expect(pendingDuplicates([item], new Set(["t-new"]))).toHaveLength(0);
  });

  it("counts a merged copy as an update of the transcript already there", () => {
    expect(answeredCounts(report, {})).toEqual({ added: 1, updated: 0, duplicate: 0, rejected: 0 });
    expect(answeredCounts(report, { "t-new": { ok: true, text: "x", merged: "Pricing interview" } })).toEqual({
      added: 0,
      updated: 1,
      duplicate: 0,
      rejected: 0,
    });
  });

  it("quotes both titles", () => {
    expect(fill(en.dupBody, { file: "A", title: "A" })).toBe("“A” looks like “A”, which is already in your library. Merge them?");
    expect(fill(el.dupBody, { file: "Α", title: "Β" })).toContain("«Α» μοιάζει με το «Β»");
  });
});

describe("Connect outcomes cross the IPC as kinds (R3-M3)", () => {
  it("shows the Greek sentence for every kind, and the core's English only in English", () => {
    const failed = { ok: false, message: "C:\\cfg.json is read-only, so nothing was changed.", message_kind: "read_only", message_path: "C:\\cfg.json", snippet: null, needs_restart: false };
    expect(connectMessage(failed, el, "Cursor")).toBe(fill(el.k_connect_read_only, { path: "C:\\cfg.json" }));
    expect(connectMessage({ ...failed, message_kind: "client_running" }, el, "Claude Desktop")).toBe("Κλείσε εντελώς το Claude Desktop και δοκίμασε ξανά.");
    const old = { ok: false, message: "Unknown assistant", snippet: null, needs_restart: false };
    expect(connectMessage(old, en, "Cursor")).toBe("Unknown assistant");
    expect(connectMessage(old, el, "Cursor")).toBeNull();
    expect(connectMessage({ ok: true, message: "Restart Cursor", message_kind: "restart", snippet: null, needs_restart: true }, el, "Cursor")).toContain("επανεκκίνηση του Cursor");
  });

  it("says how Connect reaches the assistant from the method id", () => {
    expect(connectHow("file_merge", el, "Cursor")).toBe(fill(el.connectHow_file_merge, { name: "Cursor" }));
    expect(connectHow("cli", en, "Claude Code")).toBe("Claude Code adds the MuteScroll Desktop entry with its own command.");
    expect(connectHow("something_new", en, "X")).toBe(fill(en.connectChangeSummary, { name: "X" }));
  });
});
