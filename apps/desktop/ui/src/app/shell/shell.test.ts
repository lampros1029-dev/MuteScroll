import { describe, expect, it } from "vitest";
import {
  applyProgress,
  modelsFolder,
  rowActions,
  rowDetails,
  rowName,
  statusText,
  summarize,
  ThroughputMeter,
  toComponentRows,
  toProgressEvent,
  type ComponentRow,
} from "./components-model";
import { driveOf, formatAbout, formatBytes, formatDuration, formatSpeed } from "./format";
import { bestGpu, fullSetupLabel, hardwareCard, setupPlans, shortGpuName, toHardwareProbe } from "./hardware";
import { contentWidthFor, isScreen, requestedScreen, shortcutTarget } from "./navigation";
import { fill, shellCatalogs } from "./strings";

const MB = 1024 * 1024;
const GB = 1024 * MB;

/** Rows in the shape lane L2's `Manager::list` returns (api.rs ComponentState). */
const L2_ROWS = [
  {
    id: "llama-cpp-vulkan",
    status: "queued",
    progress: 0,
    received: 0,
    total: 40 * MB,
    name: "Answer engine",
    purpose: "Runs the models on this PC.",
    role: "runtime",
    version: "b7000",
    license: "MIT",
    source_host: "github.com",
    folder: "D:\\msd-dev-data\\components\\runtime",
  },
  {
    id: "embeddinggemma-2-q8",
    status: "queued",
    progress: 0,
    received: 0,
    total: 310 * MB,
    name: "Meaning search",
    role: "embed",
    model_name: "EmbeddingGemma-2",
    license: "Gemma",
    source_host: "huggingface.co",
    folder: "D:\\msd-dev-data\\components\\models",
  },
  {
    id: "qwen3.5-2b-q4km",
    status: "queued",
    progress: 0,
    received: 0,
    total: 1.3 * GB,
    name: "Answer model · starter",
    role: "chat",
    model_name: "Qwen3.5-2B",
    license: "Apache-2.0",
    source_host: "huggingface.co",
    folder: "D:\\msd-dev-data\\components\\models",
  },
];

const RERANK_ROW = {
  id: "rerank",
  status: "queued",
  progress: 0,
  received: 0,
  total: 157 * MB,
  name: "Better ranking",
  purpose: "Puts the closest passages first.",
  role: "rerank",
  model_name: "multilingual-reranker-small",
  license: "Apache-2.0",
  source_host: "huggingface.co",
  folder: "D:\\msd-dev-data\\components\\models",
};

const PROBE = {
  memory_gb: 16,
  search_ready: true,
  ram_total_mb: 16 * 1024,
  cpu_name: "AMD Ryzen 5 3600",
  physical_cores: 6,
  gpus: [
    { name: "Microsoft Basic Render Driver", software: true, dedicated_vram_mb: 0 },
    { name: "NVIDIA GeForce GTX 1660 SUPER", discrete: true, dedicated_vram_mb: 6 * 1024 },
  ],
  tier: "t3",
  chat_device: "gpu",
  free_disk_bytes: 120 * GB,
};

describe("format", () => {
  it("formats sizes the way File Explorer does, with a Greek decimal comma", () => {
    expect(formatBytes(310 * MB, "en")).toBe("310 MB");
    expect(formatBytes(1.6 * GB, "en")).toBe("1.6 GB");
    expect(formatBytes(1.6 * GB, "el")).toBe("1,6 GB");
    expect(formatBytes(44 * GB, "en")).toBe("44 GB");
    expect(formatBytes(0, "en")).toBe("0 B");
    expect(formatSpeed(12.4 * MB, "en")).toBe("12.4 MB/s");
    expect(formatSpeed(12.4 * MB, "el")).toBe("12,4 MB/s");
  });

  it("formats times left", () => {
    expect(formatDuration(70, "en")).toBe("1 min 10 s");
    expect(formatDuration(45, "en")).toBe("45 s");
    expect(formatDuration(3720, "en")).toBe("1 h 2 min");
    expect(formatDuration(70, "el")).toBe("1 λεπ. 10 δευτ.");
    expect(formatAbout(170, "en")).toBe("about 3 min");
    expect(formatAbout(30, "en")).toBe("less than 1 min");
    expect(formatAbout(170, "el")).toBe("περίπου 3 λεπτά");
  });

  it("reads the drive of a Windows path", () => {
    expect(driveOf("d:\\msd-dev-data\\components")).toBe("D:");
    expect(driveOf("C:/Users/x")).toBe("C:");
    expect(driveOf("\\\\server\\share")).toBeNull();
    expect(driveOf(null)).toBeNull();
  });
});

describe("components model", () => {
  it("reads lane L2 rows and the early mock rows", () => {
    const rows = toComponentRows(L2_ROWS);
    expect(rows.map((row) => row.role)).toEqual(["runtime", "embed", "chat"]);
    expect(rows[2].modelName).toBe("Qwen3.5-2B");
    const mock = toComponentRows([
      { id: "search", status: "ready", progress: 100, received: 1, total: 1 },
      { id: "embed", status: "queued", progress: 0, received: 0, total: 100 },
      { id: "answers", status: "downloading", progress: 34, received: 34, total: 100 },
    ]);
    expect(mock.map((row) => row.id)).toEqual(["embed", "answers"]);
    expect(mock[1].role).toBe("chat");
    expect(toComponentRows(null)).toEqual([]);
    expect(toComponentRows({ id: "embed", status: "weird" })[0].status).toBe("queued");
  });

  it("merges components://progress events with speed and time left", () => {
    const rows = toComponentRows(L2_ROWS);
    const event = toProgressEvent({
      id: "qwen3.5-2b-q4km",
      status: "downloading",
      received: 0.43 * 1.3 * GB,
      total: 1.3 * GB,
      progress: 43,
      speed_bps: 12.4 * MB,
      eta_secs: 70,
    });
    expect(event).not.toBeNull();
    const next = applyProgress(rows, event!);
    const chat = next[2];
    expect(statusText(chat, shellCatalogs.en, "en")).toBe("Downloading 43% · 12.4 MB/s · 1 min 10 s left");
    expect(rowActions(chat)).toEqual(["pause", "cancel"]);
    const paused = applyProgress(next, { ...event!, status: "paused", speed_bps: null, eta_secs: null });
    expect(paused[2].speedBps).toBeNull();
    expect(statusText(paused[2], shellCatalogs.en, "en")).toBe("Paused · 43%");
    expect(rowActions(paused[2])).toEqual(["resume", "cancel"]);
    const failed = applyProgress(next, { ...event!, status: "failed", error: "The download source didn't respond." });
    expect(statusText(failed[2], shellCatalogs.en, "en")).toBe("Failed: The download source didn't respond.");
    expect(rowActions(failed[2])).toEqual(["retry"]);
    const ready = applyProgress(next, { ...event!, status: "ready", received: 1.3 * GB });
    expect(ready[2].progress).toBe(100);
    expect(rowActions(ready[2])).toEqual([]);
    expect(applyProgress(rows, { ...event!, id: "unknown" })).toEqual(rows);
  });

  it("a component the signed manifest blocks has no retry and says why in both languages", () => {
    const [blocked] = toComponentRows([
      { ...L2_ROWS[2], status: "failed", error: "This version has a known problem.", error_kind: "blocked" },
    ]);
    expect(blocked.errorKind).toBe("blocked");
    expect(rowActions(blocked)).toEqual([]);
    expect(statusText(blocked, shellCatalogs.en, "en")).toContain("known problem");
    expect(statusText(blocked, shellCatalogs.el, "el")).toContain("γνωστό πρόβλημα");
  });

  it("shows a time left only after 5 s of measured throughput", () => {
    const meter = new ThroughputMeter();
    const row: ComponentRow = { ...toComponentRows(L2_ROWS)[1], status: "downloading" };
    const at = (received: number, now: number) => meter.observe([{ ...row, received }], now)[0];
    expect(at(0, 0).speedBps).toBeNull();
    const second = at(10 * MB, 2000);
    expect(second.speedBps).toBe(5 * MB);
    expect(second.etaSecs).toBeNull();
    const later = at(30 * MB, 6000);
    expect(later.speedBps).toBe(5 * MB);
    expect(later.etaSecs).toBe(56);
  });

  it("summarizes the header and the chatbot readiness", () => {
    const rows = toComponentRows(L2_ROWS);
    const idle = summarize(rows);
    expect(idle.total).toBe(40 * MB + 310 * MB + 1.3 * GB);
    expect(idle.chatReady).toBe(false);
    expect(idle.etaSecs).toBeNull();
    const moving = applyProgress(rows, {
      id: "embeddinggemma-2-q8",
      status: "downloading",
      received: 155 * MB,
      total: 310 * MB,
      speed_bps: 10 * MB,
      eta_secs: 16,
    });
    const busy = summarize(moving);
    expect(busy.busy).toBe(true);
    expect(busy.etaSecs).toBe(Math.round((busy.remaining) / (10 * MB)));
    const ready = summarize(
      rows.map((row) => ({ ...row, status: "ready" as const, received: row.total, progress: 100 })),
    );
    expect(ready.allReady).toBe(true);
    expect(ready.chatReady).toBe(true);
    expect(ready.embedReady).toBe(true);
  });

  it("names rows in Greek by role and keeps model names in the details", () => {
    const rows = toComponentRows(L2_ROWS);
    expect(rowName(rows[2], shellCatalogs.el, "el")).toBe("Μοντέλο απαντήσεων · αρχικό");
    expect(rowName(rows[2], shellCatalogs.en, "en")).toBe("Answer model · starter");
    expect(rowDetails(rows[2], shellCatalogs.en, "en")).toBe("Qwen3.5-2B · Apache-2.0 · 1.3 GB · From huggingface.co");
    expect(rowDetails(rows[2], shellCatalogs.el, "el")).toBe("Qwen3.5-2B · Apache-2.0 · 1,3 GB · Από huggingface.co");
  });
});

describe("hardware card", () => {
  it("reads the probe and picks the discrete adapter", () => {
    const probe = toHardwareProbe(PROBE);
    expect(probe.memoryGb).toBe(16);
    expect(bestGpu(probe)?.name).toBe("NVIDIA GeForce GTX 1660 SUPER");
    expect(shortGpuName("NVIDIA GeForce GTX 1660 SUPER")).toBe("GTX 1660 SUPER");
    expect(shortGpuName("AMD Radeon(TM) RX 6600")).toBe("Radeon RX 6600");
    expect(toHardwareProbe({ memory_gb: 16, search_ready: true }).gpus).toEqual([]);
    expect(toHardwareProbe(null).memoryGb).toBe(0);
  });

  it("writes the Welcome card from the probe and the components list", () => {
    const rows = toComponentRows(L2_ROWS);
    const probe = toHardwareProbe(PROBE);
    const card = hardwareCard(probe, rows, "recommended", shellCatalogs.en, "en");
    expect(card.pcLine).toBe("This PC: 16 GB memory · GTX 1660 SUPER 6 GB");
    expect(card.setupLine).toBe("Recommended setup: 1.6 GB, saved on drive D.");
    expect(card.readinessLine).toBe("Search works now; chat after a 1.6 GB download.");
    expect(card.freeLine).toBe("D: 120 GB free");
    expect(card.notEnoughSpace).toBeNull();
    const greek = hardwareCard(probe, rows, "search", shellCatalogs.el, "el");
    expect(greek.pcLine).toBe("Αυτός ο υπολογιστής: 16 GB μνήμη · GTX 1660 SUPER 6 GB");
    expect(greek.readinessLine).toBe(
      "Η αναζήτηση λειτουργεί ήδη· η αναζήτηση βάσει νοήματος μετά από λήψη 350 MB.",
    );
    const full = hardwareCard({ ...probe, freeDiskBytes: 100 * MB }, rows, "recommended", shellCatalogs.en, "en");
    expect(full.notEnoughSpace).toContain("Not enough space on D:");
    const slow = hardwareCard({ ...probe, tier: "t0" }, rows, "search", shellCatalogs.en, "en");
    expect(slow.deviceLine).toBe(shellCatalogs.en.obSlowPc);
  });

  it("says that a PC with too little memory runs search only, and plans no answer model there", () => {
    const probe = toHardwareProbe({ ...PROBE, tier: "t0", answers_possible: false });
    expect(probe.answersPossible).toBe(false);
    expect(toHardwareProbe(PROBE).answersPossible).toBe(true);
    const rows = toComponentRows(L2_ROWS).filter((row) => row.role !== "chat");
    const card = hardwareCard(probe, rows, "search", shellCatalogs.en, "en");
    expect(card.deviceLine).toBe(shellCatalogs.en.obSmallPc);
    const done = rows.map((row) => ({ ...row, status: "ready" as const, received: row.total }));
    expect(hardwareCard(probe, done, "search", shellCatalogs.en, "en").readinessLine).toBe("Search ready");
    // A copy that is already on the disk is not downloaded, and not counted, either.
    const left = toComponentRows(L2_ROWS).map((row) =>
      row.role === "chat" ? { ...row, errorKind: "pc_too_small" as const } : row,
    );
    expect(setupPlans(left).recommended.ids).toEqual(setupPlans(left).search.ids);
  });

  it("does not call the large setup recommended on a PC where it recommends search only", () => {
    const rows = toComponentRows(L2_ROWS);
    const probe = toHardwareProbe(PROBE);
    const weak = { ...probe, tier: "t0" as const };
    expect(hardwareCard(weak, rows, "recommended", shellCatalogs.en, "en").setupLine).toBe(
      "This setup: 1.6 GB, saved on drive D.",
    );
    expect(fullSetupLabel(weak, "1.6 GB", shellCatalogs.en)).toBe("With answers (1.6 GB)");
    expect(fullSetupLabel(weak, "1,6 GB", shellCatalogs.el)).toBe("Με απαντήσεις (1,6 GB)");
    expect(fullSetupLabel(probe, "1.6 GB", shellCatalogs.en)).toBe("Recommended (1.6 GB)");
    expect(fullSetupLabel(null, "1.6 GB", shellCatalogs.en)).toBe("Recommended (1.6 GB)");
  });

  it("counts the ranking model in the setup, and never as something chat waits for", () => {
    const rows = toComponentRows([...L2_ROWS, RERANK_ROW]);
    const plans = setupPlans(rows);
    expect(plans.recommended.ids).toContain("rerank");
    expect(plans.smaller.bytes).toBe(plans.recommended.bytes);
    expect(plans.search.ids).not.toContain("rerank");
    const card = hardwareCard(toHardwareProbe(PROBE), rows, "recommended", shellCatalogs.en, "en");
    expect(card.setupLine).toBe("Recommended setup: 1.8 GB, saved on drive D.");
    expect(card.readinessLine).toBe("Search works now; chat after a 1.6 GB download.");
    const chatIn = rows.map((row) => (row.role === "rerank" ? row : { ...row, status: "ready" as const }));
    expect(hardwareCard(toHardwareProbe(PROBE), chatIn, "recommended", shellCatalogs.en, "en").readinessLine).toBe(
      shellCatalogs.en.obAllReady,
    );
  });

  it("splits the setups by role", () => {
    const plans = setupPlans(toComponentRows(L2_ROWS));
    expect(plans.search.ids).toEqual(["llama-cpp-vulkan", "embeddinggemma-2-q8"]);
    expect(plans.smaller.ids).toEqual(["llama-cpp-vulkan", "embeddinggemma-2-q8", "qwen3.5-2b-q4km"]);
    expect(plans.recommended.bytes).toBe(plans.smaller.bytes);
  });
});

describe("models folder", () => {
  it("shows the folder that holds the models, not the answer engine's folder", () => {
    const rows = [
      { role: "runtime" as const, folder: "D:\\Data\\components\\runtime\\llama-b13465" },
      { role: "embed" as const, folder: "D:\\Data\\components\\models" },
      { role: "chat" as const, folder: "D:\\Data\\components\\models" },
    ];
    expect(modelsFolder(rows)).toBe("D:\\Data\\components");
    expect(modelsFolder([rows[0]])).toBeNull();
    expect(modelsFolder([{ role: "chat", folder: "E:\\Moved" }])).toBe("E:\\Moved");
    expect(modelsFolder([])).toBeNull();
  });
});

describe("navigation", () => {
  it("maps the keyboard shortcuts", () => {
    const key = (k: string, mods: Partial<Record<"ctrlKey" | "metaKey" | "altKey" | "shiftKey", boolean>> = {}) =>
      shortcutTarget({ key: k, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods });
    expect(key("n", { ctrlKey: true })).toBe("ask");
    expect(key("O", { ctrlKey: true })).toBe("add");
    expect(key(",", { ctrlKey: true })).toBe("settings");
    expect(key("F1")).toBe("help");
    expect(key("k", { ctrlKey: true })).toBeNull();
    expect(key("n")).toBeNull();
    expect(key("n", { ctrlKey: true, shiftKey: true })).toBeNull();
  });

  it("keeps prose narrow and lists wide", () => {
    expect(contentWidthFor("home")).toBeLessThan(contentWidthFor("components"));
    expect(isScreen("components")).toBe(true);
    expect(isScreen("advanced")).toBe(false);
  });

  it("opens Connect when the core asks for it and ignores anything else", () => {
    expect(requestedScreen("connect")).toBe("connect");
    expect(requestedScreen(null)).toBeNull();
    expect(requestedScreen("settings")).toBeNull();
    expect(requestedScreen({ screen: "connect" })).toBeNull();
  });
});

describe("shell strings", () => {
  // Keys, placeholders, banned claims and translations: `copy/copy-rules.test.ts`, for all languages.
  it("fills placeholders", () => {
    expect(fill("{a} of {b}", { a: 1, b: "2 GB" })).toBe("1 of 2 GB");
    expect(fill("{missing}", {})).toBe("{missing}");
  });
});
