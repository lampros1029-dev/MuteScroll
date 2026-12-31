/**
 * Defensive readers for command results. The Rust lanes fill command bodies
 * in parallel, so every result is read by field name with fallbacks, and an
 * unexpected shape degrades to an empty value instead of crashing a screen.
 */
import type {
  AnswerEvent,
  ChatbotProfile,
  ChatDelta,
  ChatDone,
  ChatProgress,
  ChatTurn,
  Citation,
  ConnectionLogEntry,
  ConnectPreview,
  ConnectResult,
  AssistantsState,
  DetectedClient,
  ImportItem,
  ImportOutcome,
  ImportReport,
  Library,
  NearDuplicate,
  RestoreOutcome,
  SearchHit,
  SearchResponse,
  Segment,
  SelfTestResult,
  Transcript,
  TranscriptStatus,
  UncertainSpan,
} from "./bindings";
import { LANGUAGE_CODES } from "../languages";

type Raw = Record<string, unknown>;

function isRecord(value: unknown): value is Raw {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function bool(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function pick(raw: Raw, ...keys: string[]): unknown {
  for (const key of keys) {
    if (raw[key] !== undefined && raw[key] !== null) {
      return raw[key];
    }
  }
  return undefined;
}

function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

/** Lists come back as a bare array or wrapped in an object (`{ items }`, `{ transcripts }`, …). */
function listOf(raw: unknown, ...keys: string[]): unknown[] {
  if (Array.isArray(raw)) {
    return raw;
  }
  if (isRecord(raw)) {
    for (const key of [...keys, "items", "results", "data"]) {
      const value = raw[key];
      if (Array.isArray(value)) {
        return value;
      }
    }
  }
  return [];
}

export function stampFromMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) {
    return "";
  }
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${String(hours).padStart(2, "0")}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** "12:34", "[01:02:03]" or "754" seconds → milliseconds. `null` for untimed stamps. */
export function msFromStamp(stamp: string | null | undefined): number | null {
  if (!stamp) {
    return null;
  }
  const clean = stamp.replace(/[[\]]/g, "").trim();
  if (!/^\d+(:\d{1,2}){0,2}$/.test(clean)) {
    return null;
  }
  const parts = clean.split(":").map((part) => Number(part));
  let seconds = 0;
  for (const part of parts) {
    seconds = seconds * 60 + part;
  }
  return seconds * 1000;
}

/** The core writes `[12:34]`; the UI shows `12:34`. Untimed stamps (`¶ 3, no timestamp`) stay as they are. */
export function cleanStamp(stamp: string | null | undefined): string {
  if (!stamp) {
    return "";
  }
  const trimmed = stamp.trim();
  const match = /^\[(\d+(?::\d{1,2}){1,2})\]$/.exec(trimmed);
  return match ? match[1] : trimmed;
}

/** Engine statuses (`indexed`, `embedding`, `ready`, `error`) as the UI's four states. */
export function toStatus(value: unknown): TranscriptStatus | undefined {
  switch (value) {
    case "ready":
    case "indexed":
      return "ready";
    case "embedding":
      return "embedding";
    case "needs_title":
      return "needs_title";
    case "failed":
    case "error":
      return "failed";
    default:
      return undefined;
  }
}

function isoTime(value: unknown): string | null {
  if (typeof value === "string" && value) {
    return value;
  }
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return new Date(value).toISOString();
  }
  return null;
}

export function toTranscript(raw: unknown): Transcript | null {
  if (Array.isArray(raw)) {
    const [id, title, language] = raw;
    if (typeof id !== "string") {
      return null;
    }
    return { id, title: typeof title === "string" && title ? title : id, language: str(language) };
  }
  if (!isRecord(raw)) {
    return null;
  }
  const id = str(pick(raw, "id", "transcript_id", "public_id"));
  if (!id) {
    return null;
  }
  const title = str(pick(raw, "title", "name")) ?? "";
  const durationMs = num(raw.duration_ms) ?? (num(raw.duration_s) != null ? (num(raw.duration_s) as number) * 1000 : null);
  return {
    id,
    title: title || id,
    language: str(raw.language),
    creator: str(raw.creator),
    duration_ms: durationMs,
    source_url: str(raw.source_url),
    method: str(raw.method),
    job_id: str(raw.job_id),
    added_at: isoTime(pick(raw, "added_at", "created_at", "imported_at")),
    libraries: strings(pick(raw, "libraries", "library_ids")),
    passages: num(pick(raw, "passages", "chunk_count", "chunks")) ?? undefined,
    status: toStatus(raw.status),
    status_progress: num(raw.status_progress),
    timed: bool(raw.timed) ?? undefined,
    injection_flag: bool(raw.injection_flag) ?? undefined,
    is_sample: bool(raw.is_sample) ?? undefined,
  };
}

export function toTranscripts(raw: unknown): Transcript[] {
  return listOf(raw, "transcripts")
    .map(toTranscript)
    .filter((item): item is Transcript => item !== null);
}

export function toLibrary(raw: unknown): Library | null {
  if (!isRecord(raw)) {
    return null;
  }
  const id = str(pick(raw, "id", "library_id"));
  if (!id) {
    return null;
  }
  return {
    id,
    name: str(raw.name) ?? id,
    shared: bool(raw.shared) ?? true,
    transcript_count: num(pick(raw, "transcript_count", "transcripts", "count")) ?? undefined,
    total_ms: num(raw.total_ms) ?? (num(raw.total_s) != null ? (num(raw.total_s) as number) * 1000 : null),
    languages: strings(raw.languages),
    updated_at: str(pick(raw, "updated_at", "last_updated")),
    transcript_ids: strings(pick(raw, "transcript_ids", "members")),
    is_sample: bool(raw.is_sample) ?? undefined,
    is_default: bool(raw.is_default) ?? undefined,
  };
}

export function toLibraries(raw: unknown): Library[] {
  return listOf(raw, "libraries")
    .map(toLibrary)
    .filter((item): item is Library => item !== null);
}

function outcomeOf(value: unknown): ImportOutcome | null {
  const text = str(value)?.toLowerCase();
  if (!text) {
    return null;
  }
  if (text.startsWith("add") || text === "new" || text === "imported") {
    return "added";
  }
  if (text.startsWith("updat") || text.startsWith("upgrad") || text === "replaced") {
    return "updated";
  }
  if (text.startsWith("dup") || text === "same" || text === "unchanged") {
    return "duplicate";
  }
  if (text.startsWith("reject") || text === "failed" || text === "error") {
    return "rejected";
  }
  return null;
}

/**
 * Import results: a list of transcripts (Phase 1 shape), a report
 * `{ items: [...] }`, or per-file rows with `outcome`/`status`. `knownIds`
 * marks a re-import of a transcript already on this PC as "updated".
 */
export function toImportReport(raw: unknown, files: string[], knownIds: Set<string> = new Set()): ImportReport {
  const rows = listOf(raw, "items", "files", "reports");
  const items: ImportItem[] = rows.map((row, index) => {
    const file = files[index] ?? "";
    if (!isRecord(row)) {
      return { file, outcome: "rejected", transcript: null, reason: null, passages: null };
    }
    const nested = isRecord(row.transcript) ? toTranscript(row.transcript) : null;
    const transcript = nested ?? (row.title !== undefined || row.id !== undefined ? toTranscript(row) : null);
    const rejected = str(pick(row, "rejected", "error"));
    const explicit = outcomeOf(pick(row, "verdict", "outcome", "status", "result"));
    let outcome: ImportOutcome = explicit ?? (rejected ? "rejected" : transcript ? "added" : "rejected");
    if (!explicit && outcome === "added" && transcript && knownIds.has(transcript.id)) {
      outcome = "updated";
    }
    return {
      file: str(pick(row, "file", "file_name", "path")) || file || transcript?.title || "",
      outcome,
      transcript,
      reason: str(pick(row, "reason", "rejected", "error", "message")),
      passages: num(pick(row, "passages", "chunk_count", "chunks")) ?? transcript?.passages ?? null,
      reason_kind: str(row.reason_kind) || null,
      near_duplicate: toNearDuplicate(row.near_duplicate),
      upgraded: (str(pick(row, "verdict", "outcome")) ?? "").toLowerCase().startsWith("upgrad"),
    };
  });
  return { items };
}

/** Group EN's `NearDuplicate`: an existing transcript the import looks like. */
export function toNearDuplicate(raw: unknown): NearDuplicate | null {
  if (!isRecord(raw)) {
    return null;
  }
  const id = str(raw.transcript_id);
  if (!id) {
    return null;
  }
  const similarity = num(raw.similarity);
  return { transcript_id: id, title: str(raw.title) || id, similarity: similarity ?? 0 };
}

export function importedTranscripts(report: ImportReport): Transcript[] {
  return report.items
    .filter((item) => item.outcome !== "rejected" && item.transcript !== null)
    .map((item) => item.transcript as Transcript);
}

export function toDownloadsScan(raw: unknown): string[] {
  const rows = listOf(raw, "files", "paths", "found");
  return rows
    .map((row) => (typeof row === "string" ? row : isRecord(row) ? str(pick(row, "path", "file")) : null))
    .filter((item): item is string => Boolean(item));
}

function toUncertain(raw: unknown): UncertainSpan[] {
  const spans: UncertainSpan[] = [];
  for (const item of listOf(raw)) {
    if (isRecord(item) && typeof item.text === "string" && item.text.trim()) {
      const reason = str(item.reason);
      spans.push(reason ? { text: item.text, reason } : { text: item.text });
    }
  }
  return spans;
}

export function toSegments(raw: unknown): Segment[] {
  return listOf(raw, "segments")
    .map((row, index) => {
      if (!isRecord(row) || typeof row.text !== "string") {
        return null;
      }
      return {
        idx: num(row.idx) ?? index,
        start_ms: num(row.start_ms),
        end_ms: num(row.end_ms),
        speaker: str(row.speaker),
        text: row.text,
        uncertain: [
          ...toUncertain(row.uncertain),
          ...strings(row.uncertain_words).map((text) => ({ text })),
        ],
      } satisfies Segment;
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);
}

export function toSearchHit(raw: unknown, index = 0): SearchHit | null {
  if (!isRecord(raw)) {
    return null;
  }
  const transcriptId = str(pick(raw, "transcript_id", "transcript"));
  const text = str(pick(raw, "text", "snippet", "quote"));
  if (!transcriptId || text == null) {
    return null;
  }
  const startMs = num(raw.start_ms);
  const linkKind = str(raw.link_kind);
  const seek = linkKind === "source" ? str(raw.link) : null;
  return {
    id: str(pick(raw, "id", "public_id", "chunk_id")) ?? `${transcriptId}-${index}`,
    transcript_id: transcriptId,
    timestamp: cleanStamp(str(raw.timestamp)) || stampFromMs(startMs),
    text,
    title: str(pick(raw, "title", "transcript_title")) || undefined,
    start_ms: startMs,
    end_ms: num(raw.end_ms),
    // A passage can hold more than one speaker; naming only the first would credit Speaker 2's
    // question to Speaker 1.
    speaker: str(raw.speaker) ?? (strings(raw.speakers).join(", ") || null),
    source_url: str(raw.source_url),
    deep_link: seek ?? str(pick(raw, "deep_link", "seek_url")),
    score: num(raw.score),
    bm25_rank: num(raw.bm25_rank),
    dense_rank: num(raw.dense_rank),
    rerank_score: num(raw.rerank_score),
    library_ids: strings(pick(raw, "library_ids", "libraries")),
    language: str(raw.language),
  };
}

export function toSearchResponse(raw: unknown): SearchResponse {
  const toHits = (rows: unknown[]) =>
    rows.map((row, index) => toSearchHit(row, index)).filter((item): item is SearchHit => item !== null);
  const results = toHits(listOf(raw, "results", "hits"));
  const record = isRecord(raw) ? raw : {};
  return {
    results,
    confidence: str(record.confidence) || (results.length === 0 ? "none" : "medium"),
    search_mode: str(pick(record, "search_mode", "mode")) || "keyword",
    note: str(record.note),
    rerank_mode: str(record.rerank_mode) || "none",
    closest: toHits(Array.isArray(record.closest) ? record.closest : []),
  };
}

export function toCitation(raw: unknown, index = 0): Citation | null {
  let value = raw;
  if (typeof raw === "string") {
    try {
      value = JSON.parse(raw);
    } catch {
      return null;
    }
  }
  if (!isRecord(value)) {
    return null;
  }
  const transcriptId = str(pick(value, "transcript_id", "transcript"));
  const quote = str(value.quote);
  const windowText = str(pick(value, "text", "snippet"));
  const text = quote && quote.trim() ? quote : windowText;
  if (!transcriptId || text == null) {
    return null;
  }
  const startMs = num(value.start_ms);
  // An answer source (it has `open_url`) carries the source page at that second in `source_url`.
  const isAnswerSource = typeof value.open_url === "string";
  const sourceUrl = str(value.source_url);
  return {
    transcript_id: transcriptId,
    timestamp: cleanStamp(str(value.timestamp)) || stampFromMs(startMs),
    text,
    n: num(pick(value, "n", "number", "index")) ?? index + 1,
    title: str(pick(value, "title", "transcript_title")) || undefined,
    start_ms: startMs,
    end_ms: num(value.end_ms),
    source_url: isAnswerSource ? null : sourceUrl,
    deep_link: isAnswerSource ? sourceUrl : str(pick(value, "deep_link", "seek_url")),
    ...(quote && quote.trim() && windowText && windowText !== quote ? { context: windowText } : {}),
  };
}

export function toCitations(raw: unknown): Citation[] {
  return listOf(raw, "citations", "sources")
    .map((row, index) => toCitation(row, index))
    .filter((item): item is Citation => item !== null);
}

/** Phase 1 `chat_ask` returns a list of `{ kind, text }` events instead of streaming. */
export function isAnswerEventList(raw: unknown): raw is AnswerEvent[] {
  return (
    Array.isArray(raw) &&
    raw.length > 0 &&
    raw.every((item) => isRecord(item) && typeof item.kind === "string") &&
    raw.some((item) => (item as Raw).kind === "answer")
  );
}

export function doneFromEvents(events: AnswerEvent[]): ChatDone {
  const answer = [...events].reverse().find((event) => event.kind === "answer")?.text ?? "";
  const label = events.find((event) => event.kind === "label")?.text ?? null;
  const confidence = events.find((event) => event.kind === "confidence")?.text ?? null;
  const flags = events.filter((event) => event.kind === "flag" && event.text).map((event) => event.text as string);
  const citations = events
    .filter((event) => event.kind === "citation")
    .map((event, index) => toCitation(event.text, index))
    .filter((item): item is Citation => item !== null);
  return { answer, citations, label, confidence, flags };
}

export function toDelta(raw: unknown): ChatDelta | null {
  if (typeof raw === "string") {
    return { text: raw };
  }
  if (!isRecord(raw)) {
    return null;
  }
  const text = str(pick(raw, "text", "delta", "token", "content"));
  if (text == null) {
    return null;
  }
  return { text, request_id: str(pick(raw, "request_id", "turn_id", "id")) ?? undefined };
}

export function toDone(raw: unknown): ChatDone {
  if (Array.isArray(raw) && isAnswerEventList(raw)) {
    return doneFromEvents(raw);
  }
  const record = isRecord(raw) ? raw : {};
  const status = str(record.status);
  const cited = toCitations(pick(record, "citations") ?? []);
  const badges = listOf(record.badges)
    .map((badge) =>
      isRecord(badge) && typeof badge.kind === "string"
        ? { kind: badge.kind, detail: str(badge.detail) ?? "", value: str(badge.value) }
        : null,
    )
    .filter((badge): badge is NonNullable<typeof badge> => badge !== null);
  const flags = strings(pick(record, "flags"));
  const sources = toCitations(record.sources ?? []);
  const citedNumbers = Array.isArray(record.cited)
    ? record.cited.filter((n): n is number => typeof n === "number" && Number.isInteger(n))
    : [];
  const kind = str(record.kind);
  return {
    request_id: str(pick(record, "request_id", "turn_id", "id")) ?? undefined,
    answer: str(record.answer) || str(record.text) || undefined,
    citations: cited.length > 0 ? cited : status === "refused" ? [] : citedSources(sources, citedNumbers),
    label: str(pick(record, "label", "ai_label")) || null,
    confidence: str(record.confidence) || null,
    refused: bool(record.refused) ?? (status === "refused" ? true : undefined),
    stopped: bool(pick(record, "stopped", "cancelled")) ?? (status === "stopped" ? true : undefined),
    summary: bool(record.summary) ?? (kind === "summary" ? true : undefined),
    flags: flags.length > 0 ? flags : badges.map((badge) => badge.detail).filter(Boolean),
    badges,
    error: str(record.error),
    status: status ?? undefined,
    conversation_id: str(record.conversation_id),
    closest: toCitations(record.closest ?? []),
    candidates: toTranscripts(record.candidates ?? []),
    low_confidence: bool(record.low_confidence) ?? undefined,
    kind: kind ?? undefined,
    text: str(record.text) ?? undefined,
    sources,
    cited: citedNumbers,
    language: str(record.language) || null,
    model: str(record.model) || null,
    chatbot_id: str(record.chatbot_id) || null,
  };
}

/**
 * The sources an answer cites, in order of first use (Rust `ChatDone::finish_fields`), or every
 * source read when the answer cites none.
 */
export function citedSources(sources: Citation[], cited: number[]): Citation[] {
  if (cited.length === 0) {
    return sources;
  }
  return cited
    .map((n) => sources.find((source) => source.n === n))
    .filter((source): source is Citation => source !== undefined);
}

/** `chat://sources`: the passages an answer is about to read, sent before the first token. */
export function toSources(raw: unknown): { request_id?: string; sources: Citation[]; confidence: string | null } | null {
  if (!isRecord(raw)) {
    return null;
  }
  return {
    request_id: str(raw.request_id) ?? undefined,
    sources: toCitations(raw.sources ?? []),
    confidence: str(raw.confidence),
  };
}

/** `chat://status`: queued, reading or slow, with a plain message. */
export function toChatStatus(raw: unknown): { request_id?: string; kind: string; text: string } | null {
  if (!isRecord(raw) || typeof raw.text !== "string") {
    return null;
  }
  return { request_id: str(raw.request_id) ?? undefined, kind: str(raw.kind) ?? "", text: raw.text };
}

/** `chat_get`: the messages of one conversation, paired into question and answer turns. */
export function toConversation(raw: unknown): Array<{ question: string; done: ChatDone }> {
  const turns: Array<{ question: string; done: ChatDone }> = [];
  let question: string | null = null;
  for (const item of listOf(raw, "messages")) {
    if (!isRecord(item)) {
      continue;
    }
    if (item.role === "user") {
      question = str(item.text) ?? "";
    } else if (item.role === "assistant" && question !== null) {
      turns.push({ question, done: toDone(item) });
      question = null;
    }
  }
  return turns;
}

export function toProgress(raw: unknown): ChatProgress | null {
  if (!isRecord(raw)) {
    return null;
  }
  const done = num(pick(raw, "done", "current", "step"));
  const total = num(pick(raw, "total", "steps"));
  if (done == null || total == null || total <= 0) {
    return null;
  }
  return { done, total, request_id: str(pick(raw, "request_id", "turn_id")) ?? undefined };
}

/** Recent chats: `ChatTurn[]`, or the Phase 1 list of plain message strings. */
export function toChatTurns(raw: unknown): ChatTurn[] {
  return listOf(raw, "chats", "conversations", "turns")
    .map((item) => {
      if (typeof item === "string") {
        return { question: item, answer: "" };
      }
      if (!isRecord(item)) {
        return null;
      }
      const question = str(pick(item, "question", "title", "prompt"));
      if (!question) {
        return null;
      }
      return {
        id: str(pick(item, "id", "conversation_id")) ?? undefined,
        conversation_id: str(pick(item, "conversation_id", "id")),
        label: str(item.label) || null,
        question,
        answer: str(pick(item, "answer", "last_answer")) ?? "",
        chatbot: str(pick(item, "chatbot", "chatbot_id")),
        citations: toCitations(item.citations ?? []),
        created_at: str(pick(item, "created_at", "at")),
      } satisfies ChatTurn;
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);
}

const VOICES = ["neutral", "coach", "teacher", "researcher"] as const;
const ANSWER_LANGUAGES: readonly ChatbotProfile["language"][] = ["auto", ...LANGUAGE_CODES];
const LENGTHS = ["short", "normal", "detailed"] as const;
const STRICTNESS = ["strict", "balanced"] as const;

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
  return typeof value === "string" && (allowed as readonly string[]).includes(value) ? (value as T) : fallback;
}

export function toChatbot(raw: unknown, fallback: ChatbotProfile): ChatbotProfile | null {
  if (!isRecord(raw)) {
    return null;
  }
  const id = str(raw.id);
  if (!id) {
    return null;
  }
  return {
    id,
    name: str(raw.name) || fallback.name,
    description: str(raw.description) ?? fallback.description,
    voice: oneOf(raw.voice, VOICES, fallback.voice),
    instructions: (str(raw.instructions) ?? "").slice(0, 600),
    language: oneOf(raw.language, ANSWER_LANGUAGES, fallback.language),
    length: oneOf(raw.length, LENGTHS, fallback.length),
    strictness: oneOf(raw.strictness, STRICTNESS, fallback.strictness),
    starters: strings(raw.starters).slice(0, 4),
    libraries: strings(pick(raw, "libraries", "library_ids")),
    is_default: bool(raw.is_default) ?? undefined,
    warning: str(raw.warning),
  };
}

export function toChatbots(raw: unknown, fallback: ChatbotProfile): ChatbotProfile[] {
  const list = listOf(raw, "chatbots", "profiles")
    .map((item) => toChatbot(item, fallback))
    .filter((item): item is ChatbotProfile => item !== null);
  if (list.length === 0 && isRecord(raw)) {
    const single = toChatbot(raw, fallback);
    return single ? [single] : [];
  }
  return list;
}

export function toDetected(raw: unknown): DetectedClient[] {
  return listOf(raw, "clients")
    .map((item) => {
      if (!isRecord(item)) {
        return null;
      }
      const id = str(pick(item, "id", "client"));
      if (!id) {
        return null;
      }
      return {
        id,
        found: bool(pick(item, "found", "detected", "installed")) ?? false,
        connected: bool(pick(item, "connected", "configured")) ?? undefined,
        label: str(item.label) ?? undefined,
        needs_repair: bool(item.needs_repair) ?? false,
      } satisfies DetectedClient;
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);
}

export function toPreview(raw: unknown): ConnectPreview {
  if (typeof raw === "string") {
    return { summary: "", snippet: raw.trim() || null, path: null, method: null };
  }
  const record = isRecord(raw) ? raw : {};
  return {
    summary: str(pick(record, "summary", "description")) ?? "",
    snippet: str(pick(record, "snippet", "preview", "diff", "command")),
    path: str(pick(record, "path", "file", "config_path")),
    method: str(pick(record, "method", "kind")),
    url: str(record.url),
    command: str(record.command),
    before: str(record.before),
    after: str(record.after),
    libraries: strings(record.libraries),
  };
}

export function toConnectResult(raw: unknown): ConnectResult {
  if (typeof raw === "boolean") {
    return { ok: raw, message: null, snippet: null, needs_restart: true };
  }
  const record = isRecord(raw) ? raw : {};
  return {
    ok: bool(pick(record, "ok", "applied", "success")) ?? Array.isArray(raw),
    message: str(pick(record, "message", "error")),
    message_kind: str(record.message_kind),
    message_path: str(record.message_path),
    snippet: str(pick(record, "snippet", "manual")),
    needs_restart: bool(pick(record, "needs_restart", "restart")) ?? true,
    needs_confirm: bool(record.needs_confirm) ?? false,
    path: str(record.path),
    opened: str(record.opened),
  };
}

/** The "Allow assistants" switch with per-client answers; a bare boolean is the Phase 1 shape. */
export function toAssistantsState(raw: unknown): AssistantsState {
  if (typeof raw === "boolean") {
    return { allowed: raw, pending: [], clients: {} };
  }
  const record = isRecord(raw) ? raw : {};
  const clients: Record<string, boolean> = {};
  if (isRecord(record.clients)) {
    for (const [name, value] of Object.entries(record.clients)) {
      if (typeof value === "boolean") {
        clients[name] = value;
      }
    }
  }
  return { allowed: bool(record.allowed) ?? false, pending: strings(record.pending), clients };
}

export function toSelfTest(raw: unknown): SelfTestResult {
  if (typeof raw === "boolean") {
    return { ok: raw, notes: [] };
  }
  const record = isRecord(raw) ? raw : {};
  return {
    ok: bool(pick(record, "ok", "passed")) ?? false,
    notes: strings(pick(record, "notes", "checks", "messages")),
  };
}

export function toConnectionLog(raw: unknown): ConnectionLogEntry[] {
  return listOf(raw, "entries", "log")
    .map((item) => {
      if (!isRecord(item)) {
        return null;
      }
      const client = str(pick(item, "client", "id"));
      if (!client) {
        return null;
      }
      return {
        client,
        tool: str(item.tool),
        at: str(pick(item, "at", "time", "created_at")),
        allowed: bool(pick(item, "allowed", "connected")),
        query_len: num(pick(item, "query_len", "query_length")),
      } satisfies ConnectionLogEntry;
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);
}

/** `true`, `{ ok: true }` and a non-empty path string all mean the action finished. */
export function toOk(raw: unknown): boolean {
  if (typeof raw === "boolean") {
    return raw;
  }
  if (typeof raw === "string") {
    return raw.length > 0;
  }
  if (isRecord(raw)) {
    if (raw.cancelled === true) {
      return false;
    }
    return bool(pick(raw, "ok", "success")) ?? true;
  }
  return raw !== undefined && raw !== null;
}

/** A path or message an action returned, when it returned one. */
export function toPathResult(raw: unknown): string | null {
  if (typeof raw === "string") {
    return raw || null;
  }
  if (isRecord(raw)) {
    return str(pick(raw, "path", "file", "folder", "dir"));
  }
  return null;
}

/** `backup_restore` / `repair_restore_backup` (msd-types `RestoreOutcome`). */
export function toRestoreOutcome(raw: unknown): (RestoreOutcome & { ok: boolean }) | null {
  if (!isRecord(raw)) {
    return null;
  }
  const count = (value: unknown) => {
    const n = num(value);
    return n != null && n >= 0 ? Math.floor(n) : undefined;
  };
  return {
    ok: toOk(raw),
    cancelled: raw.cancelled === true,
    transcripts: count(raw.transcripts),
    imported: count(raw.imported),
    failed: strings(raw.failed),
    catalog_restored: bool(raw.catalog_restored) ?? undefined,
    libraries: count(raw.libraries),
    titles: count(raw.titles),
  };
}

/** The `settings_get` / `settings_set` fields the screens read beyond theme and language. */
export type SettingsView = {
  /** The UI language the core writes its own messages in (the safe-mode banner). */
  language: string | null;
  safeMode: boolean;
  safeModeBanner: string | null;
  /** Bytes per second; null = no limit. Undefined when the core does not send the field yet. */
  downloadLimitBps: number | null | undefined;
  /** Undefined when the core does not send the field yet. */
  offline: boolean | undefined;
  onboarded: boolean | undefined;
  onboardingStep: number | undefined;
  /** Group SH: the update-check switch (undefined until the core sends it). */
  updateChecks?: boolean | undefined;
  /** Group RT: ask before downloading on a metered connection. */
  askOnMetered?: boolean | undefined;
  /** Group RT: keep background embedding on battery. */
  embedOnBattery?: boolean | undefined;
};

export function toSettingsView(raw: unknown): SettingsView {
  const record = isRecord(raw) ? raw : {};
  const safeMode = record.safe_mode === true;
  const limit = record.download_limit_bps;
  const step = num(record.onboarding_step);
  return {
    language: str(record.language) || null,
    safeMode,
    safeModeBanner: safeMode ? str(record.safe_mode_banner) || null : null,
    downloadLimitBps:
      limit === null ? null : typeof limit === "number" && Number.isFinite(limit) ? (limit > 0 ? Math.floor(limit) : null) : undefined,
    offline: bool(record.offline) ?? undefined,
    onboarded: bool(record.onboarded) ?? undefined,
    onboardingStep: step != null && Number.isInteger(step) && step >= 0 ? step : undefined,
    updateChecks: bool(record.update_checks) ?? undefined,
    askOnMetered: bool(record.ask_on_metered) ?? undefined,
    embedOnBattery: bool(record.embed_on_battery) ?? undefined,
  };
}

/** `assistants://pending` carries the client name (a string); tolerate `{ client }` too. */
export function toPendingClient(raw: unknown): string | null {
  const name = typeof raw === "string" ? raw : isRecord(raw) ? str(pick(raw, "client", "name")) : null;
  const trimmed = name?.trim() ?? "";
  return trimmed ? trimmed : null;
}

/**
 * The source link for a citation: the core's deep link, or the source URL
 * with `t=<seconds>` appended. Only https links are offered.
 */
export function sourceLink(item: { deep_link?: string | null; source_url?: string | null; start_ms?: number | null; timestamp?: string }): string | null {
  const direct = item.deep_link ?? null;
  if (direct && /^https:\/\//i.test(direct)) {
    return direct;
  }
  const base = item.source_url ?? null;
  if (!base || !/^https:\/\//i.test(base)) {
    return null;
  }
  const ms = item.start_ms ?? msFromStamp(item.timestamp);
  if (ms == null) {
    return base;
  }
  try {
    const url = new URL(base);
    url.searchParams.set("t", String(Math.floor(ms / 1000)));
    return url.toString();
  } catch {
    return null;
  }
}
