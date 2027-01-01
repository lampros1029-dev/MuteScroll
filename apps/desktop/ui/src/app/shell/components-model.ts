/**
 * Download-panel model. Mirrors `ComponentState` and `ComponentProgress` in
 * `crates/msd-types/src/api.rs` (lane L2) and reads every field defensively,
 * so the panel works with today's mock rows and with the real manager.
 */
import { copyFor } from "../../copy";
import { formatBytes, formatDuration, formatSpeed, percentOf } from "./format";
import { fill, type ShellStrings } from "./strings";
import type { UiLanguage } from "../theme";

export type ComponentStatus =
  | "queued"
  | "downloading"
  | "verifying"
  | "ready"
  | "paused"
  | "waiting"
  | "failed";

export type ComponentRole = "runtime" | "embed" | "chat" | "rerank" | "other";

export type ComponentRow = {
  id: string;
  status: ComponentStatus;
  progress: number;
  received: number;
  total: number;
  name: string | null;
  purpose: string | null;
  role: ComponentRole;
  version: string | null;
  modelName: string | null;
  license: string | null;
  sourceHost: string | null;
  speedBps: number | null;
  etaSecs: number | null;
  error: string | null;
  /** The core's error kind (`ComponentState.error_kind`): the UI writes its own EN/EL text. */
  errorKind: ErrorKind | null;
  folder: string | null;
  /** First download address (`ComponentState.url`). */
  url: string | null;
  /** Nobody asked for this file yet (`ComponentState.in_queue` is false on an untouched row). */
  untouched: boolean;
};

export type ErrorKind =
  | "offline"
  | "metered"
  | "network"
  | "disk_full"
  | "hash_mismatch"
  | "installed_damaged"
  | "source_failed"
  | "io"
  | "blocked"
  /** An answer model on a PC with too little memory for one: it can only be removed. */
  | "pc_too_small"
  | "other";

const ERROR_KINDS: readonly ErrorKind[] = [
  "offline",
  "metered",
  "network",
  "disk_full",
  "hash_mismatch",
  "installed_damaged",
  "source_failed",
  "io",
  "blocked",
  "pc_too_small",
  "other",
];

export function toErrorKind(value: unknown): ErrorKind | null {
  return ERROR_KINDS.includes(value as ErrorKind) ? (value as ErrorKind) : null;
}

/** Payload of the `components://progress` event. */
export type ComponentProgressEvent = {
  id: string;
  status: string;
  received: number;
  total: number;
  progress?: number | null;
  speed_bps?: number | null;
  eta_secs?: number | null;
  error?: string | null;
  error_kind?: string | null;
};

const STATUSES: readonly ComponentStatus[] = [
  "queued",
  "downloading",
  "verifying",
  "ready",
  "paused",
  "waiting",
  "failed",
];

function record(raw: unknown): Record<string, unknown> | null {
  return raw && typeof raw === "object" && !Array.isArray(raw)
    ? (raw as Record<string, unknown>)
    : null;
}

function str(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

export function toStatus(value: unknown): ComponentStatus {
  if (value === "waiting_for_internet") {
    return "waiting";
  }
  return STATUSES.includes(value as ComponentStatus) ? (value as ComponentStatus) : "queued";
}

/** Role from the row, else from the ids the early mocks used. */
export function toRole(role: unknown, id: string): ComponentRole {
  if (role === "runtime" || role === "embed" || role === "chat" || role === "rerank") {
    return role;
  }
  const lower = id.toLowerCase();
  if (lower === "embed" || lower.includes("embed")) {
    return "embed";
  }
  if (lower === "answers" || lower.includes("chat") || lower.includes("qwen") || lower.includes("gemma")) {
    return "chat";
  }
  if (lower.includes("llama") || lower.includes("runtime")) {
    return "runtime";
  }
  if (lower.includes("rerank")) {
    return "rerank";
  }
  return "other";
}

/**
 * One row. Returns null for the legacy "search" pseudo-row (search is built
 * in and never downloads) and for anything without an id.
 */
export function toComponentRow(raw: unknown): ComponentRow | null {
  const item = record(raw);
  const id = item ? str(item.id) : null;
  if (!item || !id || id === "search" || item.role === "search") {
    return null;
  }
  const received = num(item.received) ?? 0;
  const total = num(item.total) ?? 0;
  const status = toStatus(item.status);
  const progress =
    status === "ready" ? 100 : (num(item.progress) ?? (total > 0 ? percentOf(received, total) : 0));
  return {
    id,
    status,
    progress: Math.min(100, Math.round(progress)),
    received: status === "ready" && total > 0 ? total : received,
    total,
    name: str(item.name),
    purpose: str(item.purpose),
    role: toRole(item.role, id),
    version: str(item.version),
    modelName: str(item.model_name),
    license: str(item.license),
    sourceHost: str(item.source_host),
    speedBps: num(item.speed_bps),
    etaSecs: num(item.eta_secs),
    error: str(item.error),
    errorKind: toErrorKind(item.error_kind),
    folder: str(item.folder),
    url: str(item.url),
    untouched: status === "queued" && received === 0 && item.in_queue === false,
  };
}

export function toComponentRows(raw: unknown): ComponentRow[] {
  if (!Array.isArray(raw)) {
    const single = toComponentRow(raw);
    return single ? [single] : [];
  }
  return raw.map(toComponentRow).filter((row): row is ComponentRow => row !== null);
}

export function toProgressEvent(raw: unknown): ComponentProgressEvent | null {
  const item = record(raw);
  const id = item ? str(item.id) : null;
  if (!item || !id) {
    return null;
  }
  return {
    id,
    status: typeof item.status === "string" ? item.status : "downloading",
    received: num(item.received) ?? 0,
    total: num(item.total) ?? 0,
    progress: num(item.progress),
    speed_bps: num(item.speed_bps),
    eta_secs: num(item.eta_secs),
    error: str(item.error),
    error_kind: str(item.error_kind),
  };
}

/** Merges one progress event into the rows. Unknown ids are ignored. */
export function applyProgress(rows: ComponentRow[], event: ComponentProgressEvent): ComponentRow[] {
  return rows.map((row) => {
    if (row.id !== event.id) {
      return row;
    }
    const status = toStatus(event.status);
    const total = event.total > 0 ? event.total : row.total;
    const received = status === "ready" && total > 0 ? total : event.received;
    const progress =
      status === "ready" ? 100 : (event.progress ?? (total > 0 ? percentOf(received, total) : row.progress));
    const moving = status === "downloading";
    return {
      ...row,
      status,
      total,
      received,
      progress: Math.min(100, Math.round(progress)),
      speedBps: moving ? (event.speed_bps ?? row.speedBps) : null,
      etaSecs: moving ? (event.eta_secs ?? null) : null,
      error: status === "failed" || status === "waiting" ? (event.error ?? row.error) : null,
      errorKind:
        status === "failed" || status === "waiting"
          ? (toErrorKind(event.error_kind) ?? (event.error ? null : row.errorKind))
          : null,
    };
  });
}

type Sample = { start: number; received: number; last: number; lastReceived: number };

/**
 * Measures throughput when the backend does not send `speed_bps` (the browser
 * mock). A time left appears only after 5 s of measured throughput (6.7).
 */
export class ThroughputMeter {
  private samples = new Map<string, Sample>();

  observe(rows: ComponentRow[], now: number): ComponentRow[] {
    return rows.map((row) => {
      if (row.status !== "downloading") {
        this.samples.delete(row.id);
        return row;
      }
      let sample = this.samples.get(row.id);
      if (!sample || row.received < sample.lastReceived) {
        sample = { start: now, received: row.received, last: now, lastReceived: row.received };
        this.samples.set(row.id, sample);
      } else {
        sample.last = now;
        sample.lastReceived = row.received;
      }
      if (row.speedBps !== null) {
        return row;
      }
      const elapsed = (sample.last - sample.start) / 1000;
      if (elapsed < 1) {
        return row;
      }
      const speed = (sample.lastReceived - sample.received) / elapsed;
      if (!(speed > 0)) {
        return row;
      }
      const eta = elapsed >= 5 && row.total > row.received ? (row.total - row.received) / speed : null;
      return { ...row, speedBps: Math.round(speed), etaSecs: eta === null ? null : Math.round(eta) };
    });
  }
}

export type PanelSummary = {
  total: number;
  received: number;
  percent: number;
  remaining: number;
  etaSecs: number | null;
  active: ComponentRow | null;
  busy: boolean;
  allReady: boolean;
  /** A file search or answers need failed. The ranking model is not one: both work without it. */
  anyFailed: boolean;
  anyPaused: boolean;
  anyWaiting: boolean;
  /** Rows held until the person says yes on a metered connection. */
  anyMetered: boolean;
  /** False on a PC with too little memory for an answer model: search only, for good. */
  answersPossible: boolean;
  /** False on a search-only PC: the answer model was never asked for. */
  answersAsked: boolean;
  /** The same as `busy` and `anyMetered`, for the files answers need (not the ranking model). */
  answersBusy: boolean;
  answersMetered: boolean;
  chatReady: boolean;
  embedReady: boolean;
  chatPercent: number | null;
  chatStatus: ComponentStatus | null;
};

export function isBusy(status: ComponentStatus): boolean {
  return status === "downloading" || status === "verifying" || status === "waiting";
}

/** The signed manifest switched the ranking model off: it will not come, and nothing waits for it. */
export function isRankingOff(row: ComponentRow): boolean {
  return row.role === "rerank" && row.status === "failed" && row.errorKind === "blocked";
}

/** An answer model on a PC with too little memory to run it: only there to be removed. */
export function isUnusable(row: ComponentRow): boolean {
  return row.errorKind === "pc_too_small";
}

/** "Resume all" can do something for this row (a blocked file waits for an app update). */
export function isResumable(row: ComponentRow): boolean {
  return !isUnusable(row) && (row.status === "paused" || (row.status === "failed" && row.errorKind !== "blocked"));
}

/**
 * A setup is under way when something moves, waits, is paused or failed, or
 * holds part of a file. Rows that are only ready or untouched mean it is not,
 * and neither does a ranking model that failed: nothing waits for it.
 */
export function setupStarted(rows: ComponentRow[]): boolean {
  return rows.some(
    (row) =>
      !isUnusable(row) &&
      (isBusy(row.status) ||
        row.status === "paused" ||
        (row.status === "failed" && row.role !== "rerank") ||
        (row.status === "queued" && row.received > 0)),
  );
}

/** Search and answers are ready; only the ranking model, which they work without, is not here. */
export function readyWithoutRanking(all: ComponentRow[]): boolean {
  const rows = all.filter((row) => !isUnusable(row));
  const missing = rows.filter((row) => row.status !== "ready");
  return (
    missing.length > 0 &&
    missing.length < rows.length &&
    missing.every(
      (row) =>
        row.role === "rerank" && (row.status === "failed" || (row.status === "queued" && row.received === 0)),
    )
  );
}

/** Header numbers for the download panel and the status footer. */
export function summarize(all: ComponentRow[]): PanelSummary {
  const rows = all.filter((row) => !isUnusable(row));
  const offered = rows.filter((row) => !isRankingOff(row));
  // A search-only setup is not measured against the answer model nobody asked for. The answer
  // engine comes with the app, so on its own it does not mean that a setup began.
  const asked = offered.filter((row) => !row.untouched);
  const counted = asked.some((row) => row.role !== "runtime") ? asked : offered;
  const total = counted.reduce((sum, row) => sum + row.total, 0);
  const received = counted.reduce((sum, row) => sum + Math.min(row.received, row.total || row.received), 0);
  const remaining = counted
    .filter((row) => row.status !== "ready")
    .reduce((sum, row) => sum + Math.max(0, row.total - row.received), 0);
  const active = rows.find((row) => row.status === "downloading") ?? null;
  const speed = active?.speedBps ?? null;
  // The queue runs one file at a time, so the time left is what is still to
  // fetch at the measured speed — shown only once the active row has a time.
  const etaSecs =
    active && active.etaSecs !== null && speed && speed > 0 ? Math.round(remaining / speed) : null;
  const chat = rows.filter((row) => row.role === "chat");
  const answersPossible = all.length === 0 || chat.length > 0;
  const chatRow = chat.find((row) => row.status === "ready") ?? chat[0] ?? null;
  const embed = rows.filter((row) => row.role === "embed");
  const runtime = rows.filter((row) => row.role === "runtime");
  const runtimeReady = runtime.length === 0 || runtime.some((row) => row.status === "ready");
  // Meaning search on its own way in says nothing about answers nobody asked for.
  const answersAsked = answersPossible && !(chat.length > 0 && chat.every((row) => row.untouched));
  const forAnswers = answersAsked ? rows.filter((row) => row.role !== "rerank") : [];
  const metered = (row: ComponentRow) => row.status === "waiting" && row.errorKind === "metered";
  return {
    total,
    received,
    percent: percentOf(received, total),
    remaining,
    etaSecs,
    active,
    busy: rows.some((row) => isBusy(row.status)),
    allReady: rows.length > 0 && rows.every((row) => row.status === "ready"),
    anyFailed: rows.some((row) => row.status === "failed" && row.role !== "rerank"),
    anyPaused: rows.some((row) => row.status === "paused"),
    anyWaiting: rows.some((row) => row.status === "waiting"),
    anyMetered: rows.some(metered),
    answersPossible,
    answersAsked,
    answersBusy: forAnswers.some((row) => isBusy(row.status)),
    answersMetered: forAnswers.some(metered),
    chatReady: runtimeReady && chat.some((row) => row.status === "ready"),
    embedReady: runtimeReady && embed.some((row) => row.status === "ready"),
    chatPercent: chatRow ? chatRow.progress : null,
    chatStatus: chatRow ? chatRow.status : null,
  };
}

/** Plain name for a row, in the UI language (D11 model names go in details). */
export function rowName(row: ComponentRow, s: ShellStrings, language: UiLanguage): string {
  if (language === "en" && row.name) {
    return row.name;
  }
  switch (row.role) {
    case "runtime":
      return s.roleRuntime;
    case "embed":
      return s.roleEmbed;
    case "chat":
      return row.name && /larger|tier|4b|e4b/i.test(`${row.name} ${row.id}`) ? s.roleChatLarger : s.roleChat;
    case "rerank":
      return s.roleRerank;
    default:
      return row.name ?? s.roleOther;
  }
}

export function rowPurpose(row: ComponentRow, s: ShellStrings, language: UiLanguage): string | null {
  if (language === "en" && row.purpose) {
    return row.purpose;
  }
  switch (row.role) {
    case "runtime":
      return s.purposeRuntime;
    case "embed":
      return s.purposeEmbed;
    case "chat":
      return s.purposeChat;
    case "rerank":
      return s.purposeRerank;
    default:
      return row.purpose;
  }
}

/** "Qwen3.5-2B · Apache-2.0 · 1.3 GB · From huggingface.co" */
export function rowDetails(row: ComponentRow, s: ShellStrings, language: UiLanguage): string {
  const parts: string[] = [];
  if (row.modelName) {
    parts.push(row.modelName);
  } else if (row.version) {
    parts.push(row.version);
  }
  if (row.license) {
    parts.push(row.license);
  }
  if (row.total > 0) {
    parts.push(formatBytes(row.total, language));
  }
  if (row.sourceHost) {
    parts.push(fill(s.compSource, { host: row.sourceHost }));
  }
  return parts.join(" · ");
}

/** "Downloading 43% · 12.4 MB/s · 1 min 10 s left", "Paused", "Failed: reason". */
export function statusText(row: ComponentRow, s: ShellStrings, language: UiLanguage): string {
  if (row.errorKind === "pc_too_small") {
    return s.stPcTooSmall;
  }
  switch (row.status) {
    case "queued":
      return row.received > 0 ? s.stQueued : s.stNotDownloaded;
    case "downloading": {
      const parts = [fill(s.stDownloading, { pct: row.progress })];
      if (row.speedBps) {
        parts.push(formatSpeed(row.speedBps, language));
      }
      if (row.etaSecs !== null) {
        parts.push(fill(s.stLeft, { time: formatDuration(row.etaSecs, language) }));
      }
      return parts.join(" · ");
    }
    case "verifying":
      return s.stVerifying;
    case "ready":
      return s.stReady;
    case "paused":
      return row.progress > 0 ? fill(s.statusPausedMeter, { pct: row.progress }) : s.stPaused;
    case "waiting":
      if (row.errorKind === "metered") {
        return copyFor(language).meteredWaiting;
      }
      return row.errorKind === "offline" ? s.stOfflineMode : s.stWaiting;
    case "failed": {
      const reason = errorReason(row, s, language);
      return reason ? fill(s.stFailedReason, { reason }) : s.stFailed;
    }
  }
}

/**
 * The reason a row failed, in the UI language. Known kinds get the UI's own sentence with the
 * next step; the core's English text is shown only in the English UI, for kinds it has no
 * sentence for.
 */
export function errorReason(row: ComponentRow, s: ShellStrings, language: UiLanguage): string | null {
  switch (row.errorKind) {
    case "offline":
      return s.compOfflineMode;
    case "metered":
      return copyFor(language).k_component_metered;
    case "network":
      return s.errNetwork;
    case "disk_full":
      return s.errDiskFull;
    case "hash_mismatch":
      return s.errHashMismatch;
    case "installed_damaged":
      return s.errInstalledDamaged;
    case "source_failed":
      return s.errSourceFailed;
    case "io":
      return s.errIo;
    case "blocked":
      return copyFor(language).k_component_blocked;
    default:
      return language === "en" ? row.error : null;
  }
}

export type StatusTone = "success" | "warning" | "error" | "accent" | "neutral";

export function statusTone(status: ComponentStatus): StatusTone {
  switch (status) {
    case "ready":
      return "success";
    case "failed":
      return "error";
    case "paused":
    case "waiting":
      return "warning";
    case "downloading":
    case "verifying":
      // Ink, not the brick accent: on a downloads list red reads as an error (6.7).
      return "neutral";
    default:
      return "neutral";
  }
}

export type RowAction = "start" | "pause" | "resume" | "cancel" | "retry" | "move" | "online" | "metered";

/** Buttons shown on a row; the menu (verify, remove, folder, source) is separate. */
export function rowActions(row: ComponentRow): RowAction[] {
  if (row.errorKind === "pc_too_small") {
    return [];
  }
  switch (row.status) {
    case "queued":
      return row.received > 0 ? ["resume", "cancel"] : ["start"];
    case "downloading":
      return ["pause", "cancel"];
    case "paused":
      return ["resume", "cancel"];
    case "waiting":
      if (row.errorKind === "metered") {
        return ["metered", "cancel"];
      }
      return row.errorKind === "offline" ? ["online", "cancel"] : ["cancel"];
    case "failed":
      if (row.errorKind === "blocked") {
        // The signed manifest blocks it: nothing to retry until an app update (plan 7.5).
        return [];
      }
      return row.errorKind === "disk_full" || row.errorKind === "io" ? ["move", "retry"] : ["retry"];
    default:
      return [];
  }
}

export function canRemove(row: ComponentRow): boolean {
  return row.status === "ready" || (row.status !== "downloading" && row.status !== "verifying" && row.received > 0);
}

export type AnswersStatus = { variant: "success" | "warning" | "error" | "neutral"; label: string };

/** The answers line of the status footer. Null before the components list has loaded. */
export function answersStatus(
  rows: ComponentRow[],
  summary: PanelSummary,
  s: ShellStrings,
  offline = false,
): AnswersStatus | null {
  if (rows.length === 0) {
    return null;
  }
  if (offline && !summary.chatReady) {
    return { variant: "warning", label: s.statusOffline };
  }
  if (summary.anyFailed) {
    return { variant: "error", label: s.statusFailed };
  }
  if (summary.chatReady) {
    return { variant: "success", label: s.statusAnswersReady };
  }
  if (summary.anyPaused && !summary.busy) {
    return { variant: "warning", label: s.statusPaused };
  }
  if (summary.anyMetered) {
    // Online, but held for the person's OK: not "waiting for internet" (UX3-02).
    return { variant: "warning", label: s.statusMetered };
  }
  if (summary.anyWaiting) {
    return { variant: "warning", label: s.statusWaiting };
  }
  if (!summary.answersAsked) {
    // Search only: no download will bring answers. The meter shows how far search is.
    return summary.embedReady ? { variant: "success", label: s.statusSearchReady } : null;
  }
  return { variant: "neutral", label: s.statusAnswersLater };
}

/** The download mini-meter ("Setting up · 43%"), shown while a setup is under way. */
export function downloadMeter(rows: ComponentRow[], summary: PanelSummary, s: ShellStrings): string | null {
  if (!setupStarted(rows) || summary.allReady || readyWithoutRanking(rows)) {
    return null;
  }
  // Everything is fetched and only the fingerprint checks remain: say so instead of "100%".
  if (summary.remaining === 0 && rows.some((row) => row.status === "verifying")) {
    return s.statusVerifying;
  }
  if (nothingMoving(rows)) {
    return fill(s.statusPausedMeter, { pct: summary.percent });
  }
  return fill(s.statusSettingUp, { pct: summary.percent });
}

/** A setup that has rows left to fetch, none of them moving or queued: everything waits on the person. */
export function nothingMoving(rows: ComponentRow[]): boolean {
  const left = rows.filter((row) => row.status !== "ready" && !isUnusable(row));
  return (
    left.length > 0 &&
    left.some((row) => row.status === "paused") &&
    !left.some((row) => isBusy(row.status) || (row.status === "queued" && row.received > 0))
  );
}

/**
 * The folder Settings shows as the models folder: where the model files live, without their
 * `models` subfolder, so it matches the folder "Move to another drive" uses. The answer engine
 * row is skipped: it can run from the app's own folder.
 */
export function modelsFolder(rows: readonly Pick<ComponentRow, "role" | "folder">[]): string | null {
  const folder =
    rows.find((row) => (row.role === "chat" || row.role === "embed") && row.folder)?.folder ??
    rows.find((row) => row.role !== "runtime" && row.folder)?.folder ??
    null;
  return folder ? folder.replace(/[\\/]models[\\/]?$/i, "") : null;
}

/** Rows waiting because the connection is metered (group RT's `error_kind` "metered"). */
export function meteredRows(rows: ComponentRow[]): ComponentRow[] {
  return rows.filter((row) => row.status === "waiting" && row.errorKind === "metered");
}

/** Bytes still to download for those rows ("Download 1.6 GB now?"). */
export function meteredBytes(rows: ComponentRow[]): number {
  return meteredRows(rows).reduce((sum, row) => sum + Math.max(0, row.total - row.received), 0);
}
