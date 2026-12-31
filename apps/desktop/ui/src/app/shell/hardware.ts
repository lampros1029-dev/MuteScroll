/**
 * Hardware card for the Welcome screen. Mirrors `SystemProbe` in
 * `crates/msd-types/src/api.rs` (lane L2) and reads it defensively.
 */
import { isRankingOff, type ComponentRow } from "./components-model";
import { driveOf, formatBytes, formatGigabytes } from "./format";
import { fill, type ShellStrings } from "./strings";
import type { UiLanguage } from "../theme";

export type GpuInfo = {
  name: string;
  dedicatedVramMb: number;
  discrete: boolean;
  software: boolean;
};

export type HardwareProbe = {
  memoryGb: number;
  ramTotalMb: number;
  cpuName: string | null;
  physicalCores: number;
  gpus: GpuInfo[];
  tier: "t0" | "t1" | "t2" | "t3" | null;
  /** False on a PC with too little memory for any answer model: nothing offers one there. */
  answersPossible: boolean;
  chatDevice: "gpu" | "cpu" | null;
  freeDiskBytes: number | null;
  emulated: boolean;
};

function record(raw: unknown): Record<string, unknown> {
  return raw && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
}

function num(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : 0;
}

export function toHardwareProbe(raw: unknown): HardwareProbe {
  const item = record(raw);
  const gpus = Array.isArray(item.gpus)
    ? item.gpus
        .map((gpu) => record(gpu))
        .filter((gpu) => typeof gpu.name === "string" && gpu.name)
        .map((gpu) => ({
          name: String(gpu.name),
          dedicatedVramMb: num(gpu.dedicated_vram_mb),
          discrete: gpu.discrete === true,
          software: gpu.software === true,
        }))
    : [];
  const tier = item.tier;
  const device = item.chat_device;
  const ramTotalMb = num(item.ram_total_mb);
  return {
    memoryGb: num(item.memory_gb) || (ramTotalMb ? Math.round(ramTotalMb / 1024) : 0),
    ramTotalMb,
    cpuName: typeof item.cpu_name === "string" && item.cpu_name ? item.cpu_name : null,
    physicalCores: num(item.physical_cores),
    gpus,
    tier: tier === "t0" || tier === "t1" || tier === "t2" || tier === "t3" ? tier : null,
    answersPossible: item.answers_possible !== false,
    chatDevice: device === "gpu" || device === "cpu" ? device : null,
    freeDiskBytes: num(item.free_disk_bytes) || null,
    emulated: item.emulated === true,
  };
}

/** The adapter answers would use: the discrete one with the most video memory. */
export function bestGpu(probe: HardwareProbe): GpuInfo | null {
  const real = probe.gpus.filter((gpu) => !gpu.software);
  const discrete = real.filter((gpu) => gpu.discrete && gpu.dedicatedVramMb > 0);
  const pool = discrete.length > 0 ? discrete : [];
  return pool.sort((a, b) => b.dedicatedVramMb - a.dedicatedVramMb)[0] ?? null;
}

/** "NVIDIA GeForce GTX 1660 SUPER" → "GTX 1660 SUPER". */
export function shortGpuName(name: string): string {
  return name
    .replace(/\((R|TM)\)/gi, "")
    .replace(/^\s*NVIDIA\s+(GeForce\s+)?/i, "")
    .replace(/^\s*AMD\s+/i, "")
    .replace(/^\s*Intel\s+/i, "Intel ")
    .replace(/\s+/g, " ")
    .trim();
}

/** "This PC: 16 GB memory · GTX 1660 SUPER 6 GB" */
export function hardwareLine(probe: HardwareProbe, s: ShellStrings, language: UiLanguage): string {
  const memory = probe.memoryGb > 0 ? formatGigabytes(probe.memoryGb, language) : "—";
  let line = fill(s.obPcMemory, { memory });
  const gpu = bestGpu(probe);
  if (gpu) {
    const vramGb = Math.round(gpu.dedicatedVramMb / 1024);
    line += ` · ${shortGpuName(gpu.name)}${vramGb > 0 ? ` ${formatGigabytes(vramGb, language)}` : ""}`;
  }
  return line;
}

export type SetupChoice = "recommended" | "smaller" | "search";

export type SetupPlan = {
  choice: SetupChoice;
  ids: string[];
  /** Bytes still to download for this plan. */
  bytes: number;
};

function remaining(row: ComponentRow): number {
  return row.status === "ready" ? 0 : Math.max(0, row.total - row.received);
}

function plan(choice: SetupChoice, rows: ComponentRow[]): SetupPlan {
  return {
    choice,
    ids: rows.map((row) => row.id),
    bytes: rows.reduce((sum, row) => sum + remaining(row), 0),
  };
}

/** What answers need: the runtime, meaning search and the first (starter) answer model. */
function answerRows(rows: ComponentRow[]): ComponentRow[] {
  const starter = rows.find((row) => row.role === "chat");
  return rows.filter((row) => row.role === "runtime" || row.role === "embed" || row === starter);
}

/** Bytes still to download before answers work: the ranking model comes after them. */
export function bytesBeforeAnswers(rows: ComponentRow[]): number {
  return answerRows(rows).reduce((sum, row) => sum + remaining(row), 0);
}

/**
 * Recommended = every component in the manifest (a ranking model that is switched off is in no
 * plan); Smaller = what answers need and the small
 * ranking model; Search only = runtime and meaning search (T0 still downloads the embedding
 * model, 4.3).
 */
export function setupPlans(all: ComponentRow[]): Record<SetupChoice, SetupPlan> {
  const rows = all.filter((row) => !isRankingOff(row) && row.errorKind !== "pc_too_small");
  const runtime = rows.filter((row) => row.role === "runtime");
  const embed = rows.filter((row) => row.role === "embed");
  const rerank = rows.filter((row) => row.role === "rerank");
  return {
    recommended: plan("recommended", rows),
    smaller: plan("smaller", [...answerRows(rows), ...rerank]),
    search: plan("search", [...runtime, ...embed]),
  };
}

export function defaultChoice(probe: HardwareProbe): SetupChoice {
  return probe.tier === "t0" ? "search" : "recommended";
}

/** The large setup is "Recommended", except on a PC where the card recommends search only. */
export function fullSetupLabel(probe: HardwareProbe | null, size: string, s: ShellStrings): string {
  return fill(probe && defaultChoice(probe) === "search" ? s.obSetupWithAnswers : s.obSetupRecommended, { size });
}

/** Drive the components live on ("D:"), from a row's folder. */
export function componentsDrive(rows: ComponentRow[]): string | null {
  for (const row of rows) {
    const drive = driveOf(row.folder);
    if (drive) {
      return drive;
    }
  }
  return null;
}

export type HardwareCard = {
  pcLine: string;
  setupLine: string | null;
  readinessLine: string;
  deviceLine: string | null;
  freeLine: string | null;
  notEnoughSpace: string | null;
};

/** The lines of the Welcome hardware card (1.3 step 3). No time estimate. */
export function hardwareCard(
  probe: HardwareProbe,
  rows: ComponentRow[],
  choice: SetupChoice,
  s: ShellStrings,
  language: UiLanguage,
): HardwareCard {
  const plans = setupPlans(rows);
  const chosen = plans[choice];
  const drive = componentsDrive(rows) ?? "C:";
  const size = (bytes: number) => formatBytes(bytes, language);
  const answersReady = probe.answersPossible && rows.length > 0 && answerRows(rows).every((row) => row.status === "ready");
  let readinessLine: string;
  if (answersReady) {
    readinessLine = s.obAllReady;
  } else if (choice === "search") {
    readinessLine =
      rows.length > 0 && plans.search.bytes === 0
        ? s.statusSearchReady
        : fill(s.obSearchAfter, { size: size(plans.search.bytes) });
  } else {
    readinessLine = fill(s.obChatAfter, { size: size(bytesBeforeAnswers(rows)) });
  }
  const free = probe.freeDiskBytes;
  return {
    pcLine: hardwareLine(probe, s, language),
    setupLine:
      chosen.bytes > 0
        ? fill(choice === "recommended" && defaultChoice(probe) === choice ? s.obRecommended : s.obSetupSize, {
            size: size(chosen.bytes),
            letter: drive.replace(/:$/, ""),
          })
        : null,
    readinessLine,
    deviceLine: !probe.answersPossible
      ? s.obSmallPc
      : probe.tier === "t0"
        ? s.obSlowPc
        : probe.chatDevice === "cpu" || probe.emulated
          ? s.obCpuOnly
          : null,
    freeLine: free !== null ? fill(s.obFreeSpace, { drive, size: size(free) }) : null,
    notEnoughSpace:
      free !== null && chosen.bytes > free
        ? fill(s.obNotEnoughSpace, { drive, size: size(chosen.bytes) })
        : null,
  };
}
