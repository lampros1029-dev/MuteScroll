import { describe, expect, it } from "vitest";
import {
  answersStatus,
  downloadMeter,
  isResumable,
  setupStarted,
  summarize,
  toComponentRows,
} from "./components-model";
import { componentsFolder, movedFolder } from "./components-store";
import { setupPlans } from "./hardware";
import { readerRequested, screenAfterOnboarding } from "./navigation";
import { shellCatalogs } from "./strings";
import { foldWord, suggestedSearches, wordsOf } from "./suggest";
import { astryxLocale } from "../theme";

const en = shellCatalogs.en;
const MB = 1024 * 1024;

describe("suggested first searches", () => {
  const pricing = [
    "[00:04] Speaker 1: Pricing is the first thing we changed.",
    "[00:30] Speaker 2: The pricing page now lists the onboarding steps.",
    "[01:10] Speaker 1: Onboarding takes about five minutes, and pricing stays the same.",
  ].join("\n");
  const greek = [
    "[00:02] Ομιλητής 1: Η τιμολόγηση άλλαξε τον Μάρτιο.",
    "[00:15] Ομιλητής 2: Η τιμολόγηση και η εκπαίδευση συζητήθηκαν μαζί.",
    "[00:40] Ομιλητής 1: Η εκπαίδευση της ομάδας κράτησε δύο εβδομάδες.",
  ].join("\n");
  const recipes = [
    "[00:05] Speaker 1: Sourdough needs a starter and patience.",
    "[00:20] Speaker 1: Feed the sourdough starter every morning.",
  ].join("\n");

  it("reads words without timestamps or speaker labels", () => {
    expect(wordsOf("[00:04] Speaker 1: We kept it.")).toEqual(["We", "kept", "it"]);
    expect(wordsOf("[01:02:03] Ομιλητής 2: Καλημέρα σας")).toEqual(["Καλημέρα", "σας"]);
    expect(foldWord("Τιμολόγησης")).toBe("τιμολογησησ");
  });

  it("picks words said more than once, distinctive to a transcript", () => {
    const picks = suggestedSearches([pricing, greek, recipes], 3);
    expect(picks).toHaveLength(3);
    expect(picks).toContain("pricing");
    expect(picks).toContain("sourdough");
    // Common words, numbers and speaker labels never show up.
    for (const word of picks) {
      expect(["speaker", "the", "and", "about", "five", "1"]).not.toContain(word);
    }
  });

  it("keeps Greek words in their written form", () => {
    const picks = suggestedSearches([greek], 2);
    expect(picks).toEqual(expect.arrayContaining(["τιμολόγηση", "εκπαίδευση"]));
  });

  it("returns nothing for an empty library and fills gaps with one-off words", () => {
    expect(suggestedSearches([], 3)).toEqual([]);
    expect(suggestedSearches(["", "   "], 3)).toEqual([]);
    const sample = "[00:04] Speaker 1: We kept the words as they were said.";
    expect(suggestedSearches([sample], 3)).toEqual(["words", "kept"]);
  });

  it("suggests pricing for the sample interview", () => {
    const interview = [
      "Thanks for joining. Where should we start?",
      "We kept the words as they were said.",
      "What about pricing for the first 1,000 people?",
      "Pricing stays the same for the first 1,000 people, and the archive keeps every version.",
      "Every answer shows where it was said.",
    ].join("\n");
    const talk = "Κρατήσαμε τις λέξεις όπως ειπώθηκαν.\nΚάθε απάντηση δείχνει πού ειπώθηκε.";
    const picks = suggestedSearches([interview, talk], 3);
    expect(picks[0]).toBe("pricing");
    expect(picks).toHaveLength(3);
    expect(picks).not.toContain("first");
  });
});

describe("app frame navigation", () => {
  it("opens the screen onboarding hands over to", () => {
    expect(screenAfterOnboarding("search")).toBe("search");
    expect(screenAfterOnboarding("reader")).toBe("reader");
    expect(screenAfterOnboarding("home")).toBe("home");
  });

  it("shows the Reader once per open request", () => {
    expect(readerRequested(0, 0)).toBe(false);
    expect(readerRequested(1, 0)).toBe(true);
    expect(readerRequested(1, 1)).toBe(false);
    expect(readerRequested(2, 1)).toBe(true);
  });
});

describe("status footer", () => {
  const rows = (status: Record<string, string>) =>
    toComponentRows([
      { id: "llama", role: "runtime", status: status.llama ?? "ready", total: 40 * MB, received: 40 * MB },
      { id: "embed", role: "embed", status: status.embed ?? "ready", total: 310 * MB, received: 310 * MB },
      {
        id: "qwen3.5-2b",
        role: "chat",
        status: status.chat ?? "ready",
        total: 1300 * MB,
        received: status.chat === "downloading" ? 650 * MB : status.chat === "queued" ? 0 : 1300 * MB,
      },
    ]);

  it("names the state of answers, never by colour alone", () => {
    expect(answersStatus([], summarize([]), en)).toBeNull();
    const ready = rows({});
    expect(answersStatus(ready, summarize(ready), en)).toEqual({ variant: "success", label: en.statusAnswersReady });
    const failed = rows({ chat: "failed" });
    expect(answersStatus(failed, summarize(failed), en)?.label).toBe(en.statusFailed);
    const paused = rows({ chat: "paused" });
    expect(answersStatus(paused, summarize(paused), en)?.variant).toBe("warning");
    const waiting = rows({ chat: "waiting" });
    expect(answersStatus(waiting, summarize(waiting), en)?.label).toBe(en.statusWaiting);
    const later = rows({ chat: "queued" });
    expect(answersStatus(later, summarize(later), en)?.label).toBe(en.statusAnswersLater);
  });

  it("promises no answers to someone who chose search only", () => {
    const setup = (embed: string) =>
      toComponentRows([
        { id: "embed", role: "embed", status: embed, in_queue: embed === "downloading", total: 310 * MB, received: embed === "ready" ? 310 * MB : MB },
        { id: "qwen3.5-2b", role: "chat", status: "queued", in_queue: false, total: 1300 * MB, received: 0 },
      ]);
    const ready = setup("ready");
    expect(answersStatus(ready, summarize(ready), en)).toEqual({ variant: "success", label: en.statusSearchReady });
    const loading = setup("downloading");
    expect(answersStatus(loading, summarize(loading), en)).toBeNull();
  });

  it("counts only what was asked for: a search-only setup is not measured against the answer model", () => {
    const setup = (embed: string, received: number, chatInQueue: boolean) =>
      toComponentRows([
        { id: "runtime", role: "runtime", status: "ready", total: 30 * MB, received: 30 * MB, in_queue: false },
        { id: "embed", role: "embed", status: embed, total: 300 * MB, received, in_queue: embed !== "ready" },
        { id: "answers", role: "chat", status: "queued", total: 1300 * MB, received: 0, in_queue: chatInQueue },
      ]);
    const half = summarize(setup("downloading", 135 * MB, false));
    expect([half.received, half.total, half.percent]).toEqual([165 * MB, 330 * MB, 50]);
    expect(half.remaining).toBe(165 * MB);
    const done = setup("ready", 300 * MB, false);
    expect(summarize(done).percent).toBe(100);
    expect(downloadMeter(done, summarize(done), en)).toBeNull();
    // Waiting its turn counts, and so does everything while nothing was asked for yet.
    expect(summarize(setup("downloading", 135 * MB, true)).total).toBe(1630 * MB);
    const fresh = toComponentRows([
      { id: "embed", role: "embed", status: "queued", total: 300 * MB, received: 0, in_queue: false },
      { id: "answers", role: "chat", status: "queued", total: 1300 * MB, received: 0, in_queue: false },
    ]);
    expect(summarize(fresh).total).toBe(1600 * MB);
  });

  it("does not call for attention when only the ranking model failed: search and answers work", () => {
    const rerank = (status: string, received = 0) =>
      toComponentRows([{ id: "rerank", role: "rerank", status, total: 157 * MB, received }]);
    const failed = [...rows({}), ...rerank("failed")];
    expect(answersStatus(failed, summarize(failed), en)?.label).toBe(en.statusAnswersReady);
    expect(downloadMeter(failed, summarize(failed), en)).toBeNull();
    // Still shown while it downloads, and another failed file still counts.
    const moving = [...rows({}), ...rerank("downloading", 50 * MB)];
    expect(answersStatus(moving, summarize(moving), en)?.label).toBe(en.statusAnswersReady);
    expect(downloadMeter(moving, summarize(moving), en)).toMatch(/^Setting up · \d+%$/);
    const both = [...rows({ embed: "failed" }), ...rerank("failed")];
    expect(answersStatus(both, summarize(both), en)?.label).toBe(en.statusFailed);
  });

  it("does not count or wait for a ranking model that is switched off", () => {
    const off = toComponentRows([
      { id: "rerank", role: "rerank", status: "failed", error_kind: "blocked", total: 157 * MB, received: 0 },
    ]);
    // Search only, answers never asked for: nothing is being set up.
    const searchOnly = [...rows({ chat: "queued" }), ...off];
    expect(setupStarted(searchOnly)).toBe(false);
    expect(downloadMeter(searchOnly, summarize(searchOnly), en)).toBeNull();
    expect(summarize(searchOnly).total).toBe(summarize(rows({ chat: "queued" })).total);
    // Nothing the person can do starts it, so no button offers to.
    expect(searchOnly.filter(isResumable)).toEqual([]);
    const plans = setupPlans(searchOnly);
    expect(plans.recommended.ids).not.toContain("rerank");
    expect(plans.recommended.bytes).toBe(plans.smaller.bytes);
    // A paused file and one that failed for another reason can go on.
    const [paused, failed] = toComponentRows([
      { id: "a", role: "chat", status: "paused", total: 1, received: 0 },
      { id: "b", role: "rerank", status: "failed", error_kind: "network", total: 1, received: 0 },
    ]);
    expect([paused, failed].every(isResumable)).toBe(true);
  });

  it("shows the mini-meter only while a setup runs", () => {
    const ready = rows({});
    expect(downloadMeter(ready, summarize(ready), en)).toBeNull();
    const untouched = rows({ chat: "queued" });
    expect(downloadMeter(untouched, summarize(untouched), en)).toBeNull();
    const moving = rows({ chat: "downloading" });
    expect(downloadMeter(moving, summarize(moving), en)).toMatch(/^Setting up · \d+%$/);
    const checking = rows({ chat: "verifying" });
    expect(downloadMeter(checking, summarize(checking), en)).toBe("Setting up · checking files");
  });
});

describe("moving the components", () => {
  const listed = toComponentRows([
    { id: "embed", role: "embed", status: "ready", total: 1, received: 1, folder: "D:\\msd-dev-data\\components" },
  ]);

  it("reads the folder from the rows", () => {
    expect(componentsFolder(listed)).toBe("D:\\msd-dev-data\\components");
    expect(componentsFolder([])).toBeNull();
  });

  it("reports a move only when the folder changed", () => {
    const before = "D:\\msd-dev-data\\components";
    expect(movedFolder(before, { id: "embed", status: "ready", folder: "E:\\Models" }, before)).toBe("E:\\Models");
    expect(movedFolder(before, { id: "embed", status: "ready" }, "E:\\Models\\")).toBe("E:\\Models\\");
    // Cancelled dialog: the core returns the row unchanged.
    expect(movedFolder(before, { id: "embed", status: "ready", folder: "d:\\msd-dev-data\\components\\" }, before)).toBeNull();
    expect(movedFolder(null, null, null)).toBeNull();
  });
});

describe("Astryx strings follow the UI language", () => {
  it("uses the catalog Astryx ships for each language", () => {
    expect(astryxLocale("el")).toBe("el-GR");
    expect(astryxLocale("en")).toBe("en");
    expect(astryxLocale("pt")).toBe("pt-BR");
  });
});
