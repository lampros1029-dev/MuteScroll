/**
 * Browser-preview stand-in for the Rust core. It answers with the same shapes
 * the Rust lanes publish in `crates/msd-types/src/api.rs` (L1 libraries,
 * imports, reads and search; L3 `ChatDone` and the `chat://` events; L5
 * outcomes), streams answers over a mock event bus, and keeps its state in
 * localStorage so a reload behaves like the real app's on-disk library.
 */
import type {
  AppNotices,
  ChatbotProfile,
  CommandName,
  ComponentRow,
  ConnectionLogEntry,
  DiagReport,
  EventName,
  Library,
  OptionalCommandName,
  Segment,
  Settings,
  StartReport,
  SystemProbe,
  Transcript,
  UpdateStatus,
} from "./bindings";
import { COMMANDS, EVENTS, OPTIONAL_COMMANDS } from "./bindings";
import { stampFromMs } from "./adapters";
import { CORE_TEXT } from "./core-text";
import { copyFor } from "../copy";
import { isLanguage } from "../languages";

// ---------------------------------------------------------------------------
// Event bus

type Handler = (payload: unknown) => void;
const listeners = new Map<string, Set<Handler>>();

export function mockListen<T>(name: EventName, handler: (payload: T) => void): () => void {
  const set = listeners.get(name) ?? new Set<Handler>();
  const wrapped: Handler = (payload) => handler(payload as T);
  set.add(wrapped);
  listeners.set(name, set);
  return () => {
    set.delete(wrapped);
  };
}

export function mockEmit(name: EventName, payload: unknown) {
  for (const handler of listeners.get(name) ?? []) {
    handler(payload);
  }
}

// ---------------------------------------------------------------------------
// Storage

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function load<T>(key: string, fallback: T): T {
  try {
    const raw = storage()?.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown) {
  try {
    storage()?.setItem(key, JSON.stringify(value));
  } catch {
    // The preview keeps the in-memory copy.
  }
}

// ---------------------------------------------------------------------------
// Library state

type MockSegment = Segment & { uncertain_words?: string[] };
type MockTranscript = Omit<Transcript, "status"> & { segments: MockSegment[] };

type LibraryState = {
  libraries: Library[];
  transcripts: MockTranscript[];
  allowAssistants: boolean;
  connected: Record<string, boolean>;
  log: ConnectionLogEntry[];
  answers?: Record<string, boolean>;
};

const PENDING_KEY = "ms_mock_pending";

/** Client names waiting for "Allow «X» to search your libraries?". Browser tests seed this key. */
function mockPending(): string[] {
  return load<string[]>(PENDING_KEY, []).filter((item) => typeof item === "string");
}

function savePending(next: string[]) {
  save(PENDING_KEY, next);
}

/** Lane L1's default library: every transcript is in it and it cannot be deleted. */
const DEFAULT_LIBRARY: Library = { id: "lib_all", name: "All transcripts", shared: true, is_default: true };

function sampleTranscripts(): MockTranscript[] {
  return [
    {
      id: "sample-en",
      title: "Sample interview",
      language: "en",
      creator: "MuteScroll",
      duration_ms: 1_200_000,
      source_url: "https://mutescroll.xyz/desktop",
      method: "captions",
      timed: true,
      segments: [
        { idx: 0, start_ms: 4000, end_ms: 11000, speaker: "Speaker 2", text: "Thanks for joining. Where should we start?" },
        { idx: 1, start_ms: 754000, end_ms: 758000, speaker: "Speaker 1", text: "We kept the words as they were said." },
        { idx: 2, start_ms: 900000, end_ms: 905000, speaker: "Speaker 2", text: "What about pricing for the first 1,000 people?" },
        {
          idx: 3,
          start_ms: 906000,
          end_ms: 912000,
          speaker: "Speaker 1",
          text: "Pricing stays the same for the first 1,000 people, and the archive keeps every version.",
          uncertain_words: ["archive"],
        },
        { idx: 4, start_ms: 1082000, end_ms: 1086000, speaker: "Speaker 1", text: "Every answer shows where it was said." },
      ],
    },
    {
      id: "sample-el",
      title: "Sample talk",
      language: "el",
      creator: "MuteScroll",
      duration_ms: 180_000,
      method: "captions",
      timed: true,
      segments: [
        { idx: 0, start_ms: 3000, end_ms: 9000, speaker: "Speaker 1", text: "Κρατήσαμε τις λέξεις όπως ειπώθηκαν." },
        { idx: 1, start_ms: 11000, end_ms: 17000, speaker: "Speaker 1", text: "Κάθε απάντηση δείχνει πού ειπώθηκε." },
      ],
    },
  ];
}

const STATE_KEY = "ms_desktop_mock_library";

function freshState(): LibraryState {
  return {
    libraries: [{ ...DEFAULT_LIBRARY }],
    transcripts: [],
    allowAssistants: false,
    connected: {},
    log: [],
  };
}

let state: LibraryState = load<LibraryState>(STATE_KEY, freshState());

function commit() {
  save(STATE_KEY, state);
}

/** Test helper: forget every library, chat and chatbot. */
export function resetMock() {
  state = freshState();
  chatbots = [{ ...DEFAULT_CHATBOT }];
  chats = [];
  commit();
  save(CHATBOT_KEY, chatbots);
  save(CHATS_KEY, chats);
  settings = defaultSettings();
  save(SETTINGS_KEY, settings);
  jobs = freshJobs();
}

function arg<T>(args: unknown, key: string): T | undefined {
  if (!args || typeof args !== "object") {
    return undefined;
  }
  return (args as Record<string, unknown>)[key] as T | undefined;
}

function argString(args: unknown, key: string): string | null {
  const value = arg<unknown>(args, key);
  return typeof value === "string" && value ? value : null;
}

function bracket(ms: number | null): string {
  return ms == null ? "" : `[${stampFromMs(ms)}]`;
}

/** Transcript as lane L1 returns it (`duration_s`, `chunk_count`, `status: "indexed"`). */
function publicTranscript(item: MockTranscript): Record<string, unknown> {
  const { segments, duration_ms, ...rest } = item;
  return {
    ...rest,
    duration_s: duration_ms != null ? duration_ms / 1000 : null,
    status: "indexed",
    segment_count: segments.length,
    chunk_count: segments.length,
    added_at: 1_766_000_000_000,
  };
}

function inLibrary(item: MockTranscript, library: Library): boolean {
  return library.is_default === true || (item.libraries ?? []).includes(library.id);
}

/** Library as lane L1 returns it: id, name, shared, description, is_default, transcript_count. */
function libraryView(library: Library): Library {
  const members = state.transcripts.filter((item) => inLibrary(item, library));
  return {
    id: library.id,
    name: library.name,
    shared: library.shared,
    is_default: library.is_default === true,
    transcript_count: members.length,
  };
}

function slug(text: string): string {
  return (
    text
      .toLowerCase()
      .normalize("NFD")
      .replace(/[\u0300-\u036f]/g, "")
      .replace(/[^\p{L}\p{N}]+/gu, "-")
      .replace(/^-|-$/g, "") || "item"
  );
}

const STAMP_LINE = /^(?:\*\*)?\[?(\d{1,2}:\d{2}(?::\d{2})?)\]?(?:\*\*)?\s*(?:(Speaker \d+):\s*)?(.*)$/;

function parseLines(text: string): MockSegment[] {
  const segments: MockSegment[] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) {
      continue;
    }
    const match = STAMP_LINE.exec(line);
    if (match && match[3]) {
      const parts = match[1].split(":").map(Number);
      const seconds = parts.reduce((sum, part) => sum * 60 + part, 0);
      segments.push({
        idx: segments.length,
        start_ms: seconds * 1000,
        end_ms: null,
        speaker: match[2] ?? null,
        text: match[3],
      });
    } else {
      segments.push({ idx: segments.length, start_ms: null, end_ms: null, speaker: null, text: line });
    }
  }
  return segments;
}

function titleFromText(text: string, fallback: string): string {
  const first = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line && !STAMP_LINE.test(line));
  return (first ?? fallback).replace(/^#+\s*/, "").slice(0, 80) || fallback;
}

/** One row of an import result, as lane L1's `ImportItem`. */
type ImportRow = {
  file: string;
  verdict: string;
  transcript: Record<string, unknown> | null;
  reason: string | null;
  reason_kind?: string | null;
  near_duplicate?: { transcript_id: string; title: string; similarity: number } | null;
  segments: number;
  chunks: number;
};

function upsert(next: MockTranscript, file: string, library: string | null): ImportRow {
  const existing = state.transcripts.find((item) => item.id === next.id);
  if (existing) {
    const same = JSON.stringify(existing.segments) === JSON.stringify(next.segments);
    const libraries = [...new Set([...(existing.libraries ?? []), ...(library ? [library] : [])])];
    Object.assign(existing, next, { libraries });
    return {
      file,
      verdict: same ? "duplicate" : "updated",
      transcript: publicTranscript(existing),
      reason: null,
      segments: existing.segments.length,
      chunks: existing.segments.length,
    };
  }
  next.libraries = [...new Set([...(next.libraries ?? []), ...(library ? [library] : [])])];
  state.transcripts.push(next);
  return {
    file,
    verdict: "imported",
    transcript: publicTranscript(next),
    reason: null,
    segments: next.segments.length,
    chunks: next.segments.length,
  };
}

const EXTENSIONS = /\.(txt|md|srt|vtt|json|docx)$/i;

function importNames(names: string[], library: string | null): ImportRow[] {
  return names.map((path) => {
    const name = path.split(/[\\/]/).pop() ?? path;
    if (!EXTENSIONS.test(name)) {
      return {
        file: name,
        verdict: "rejected",
        transcript: null,
        reason: "We couldn't read this file. It doesn't look like a MuteScroll export.",
        reason_kind: "not_transcript",
        segments: 0,
        chunks: 0,
      };
    }
    const jobMatch = /transcript-job_([0-9a-f-]{8,})/i.exec(name);
    const id = jobMatch ? `job-${jobMatch[1].toLowerCase()}` : `file-${slug(name)}`;
    const row = upsert(
      {
        id,
        title: name.replace(EXTENSIONS, ""),
        language: null,
        job_id: jobMatch ? jobMatch[1] : null,
        timed: true,
        segments: [{ idx: 0, start_ms: 0, end_ms: null, speaker: null, text: `Imported ${name}.` }],
      },
      name,
      library,
    );
    return withNearDuplicate(row);
  });
}

/** Seed `ms_mock_near_duplicate`: the next import looks like a transcript already here (group EN). */
function withNearDuplicate(row: ImportRow): ImportRow {
  const id = typeof row.transcript?.id === "string" ? row.transcript.id : null;
  const twin = seed(NEAR_DUP_SEED_KEY) === "1" && id ? state.transcripts.find((item) => item.id !== id) : undefined;
  if (!twin) {
    return row;
  }
  storage()?.removeItem(NEAR_DUP_SEED_KEY);
  return { ...row, near_duplicate: { transcript_id: twin.id, title: twin.title, similarity: 0.91 } };
}

function targetLibrary(args: unknown): string | null {
  const wanted = argString(args, "library");
  return wanted && state.libraries.some((library) => library.id === wanted && !library.is_default) ? wanted : null;
}

/** Like the core: the two bundled files go into "All transcripts" only; the UI groups them. */
function importSample(): ImportRow[] {
  const files = ["sample-interview.txt", "sample-talk.txt"];
  return sampleTranscripts().map((item, index) => upsert(item, files[index] ?? `${item.title}.txt`, null));
}

// ---------------------------------------------------------------------------
// Search

function normalize(text: string): string {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/ς/g, "σ");
}

const STOPWORDS = new Set([
  "the", "and", "was", "were", "where", "what", "who", "did", "does", "they", "about", "for", "with",
  "this", "that", "from", "how", "why", "when", "are", "you", "our", "του", "της", "και", "που", "για",
]);

/** Search hit as lane L1's `SearchHit`: bracketed timestamp, speakers, seek link when known. */
type MockHit = {
  id: string;
  transcript_id: string;
  title: string;
  timestamp: string;
  start_ms: number | null;
  end_ms: number | null;
  text: string;
  speakers: string[];
  citation: string;
  link: string;
  link_kind: "source" | "reader";
  language: string | null;
  score: number;
  bm25_rank: number;
  matched: number;
};

function seekLink(sourceUrl: string | null | undefined, ms: number | null): string | null {
  if (!sourceUrl || ms == null) {
    return null;
  }
  const url = new URL(sourceUrl);
  url.searchParams.set("t", String(Math.floor(ms / 1000)));
  return url.toString();
}

function readerLink(transcriptId: string, ms: number | null): string {
  return `mutescroll-desktop://open?transcript=${transcriptId}&t=${Math.floor((ms ?? 0) / 1000)}`;
}

/** Keyword search like the core's BM25 path: whole-word prefixes, stopwords dropped. */
function search(args: unknown, limit = 10): MockHit[] {
  const query = argString(args, "query") ?? "";
  const terms = normalize(query)
    .split(/[^\p{L}\p{N}:]+/u)
    .filter((term) => term.length > 2 && !STOPWORDS.has(term));
  if (terms.length === 0) {
    return [];
  }
  const libraryId = argString(args, "library");
  const library = libraryId ? state.libraries.find((item) => item.id === libraryId || item.name === libraryId) : null;
  if (libraryId && !library) {
    throw `Unknown library "${libraryId}". Libraries: ${state.libraries.map((item) => item.name).join(", ")}.`;
  }
  const language = argString(args, "language");
  const transcriptId = argString(args, "transcript_id");
  const creator = argString(args, "creator");
  const hits: MockHit[] = [];
  for (const transcript of state.transcripts) {
    if (library && !inLibrary(transcript, library)) {
      continue;
    }
    if (language && transcript.language !== language) {
      continue;
    }
    // Like the core: normalized equality, then prefix.
    if (creator && !normalize(transcript.creator ?? "").startsWith(normalize(creator))) {
      continue;
    }
    if (transcriptId && transcript.id !== transcriptId) {
      continue;
    }
    for (const segment of transcript.segments) {
      const tokens = normalize(`${segment.text} ${stampFromMs(segment.start_ms)}`).split(/[^\p{L}\p{N}:]+/u);
      const matched = terms.filter((term) => tokens.some((token) => token.startsWith(term))).length;
      if (matched === 0) {
        continue;
      }
      const timestamp = segment.start_ms == null ? `¶ ${segment.idx + 1}, no timestamp` : bracket(segment.start_ms);
      const seek = seekLink(transcript.source_url, segment.start_ms);
      hits.push({
        id: `${transcript.id}-${segment.idx}`,
        transcript_id: transcript.id,
        title: transcript.title,
        timestamp,
        start_ms: segment.start_ms,
        end_ms: segment.end_ms,
        text: segment.text,
        speakers: segment.speaker ? [segment.speaker] : [],
        citation: `${transcript.title} @ ${timestamp}`,
        link: seek ?? readerLink(transcript.id, segment.start_ms),
        link_kind: seek ? "source" : "reader",
        language: transcript.language,
        score: matched / terms.length,
        bm25_rank: 0,
        matched,
      });
    }
  }
  return hits
    .sort((a, b) => b.matched - a.matched)
    .slice(0, limit)
    .map((hit, index) => ({ ...hit, bm25_rank: index + 1 }));
}

/** Lane L3's `AnswerSource`: `quote` is shown, `source_url` is already the seek link. */
function toSource(hit: MockHit, index: number) {
  return {
    n: index + 1,
    chunk_id: hit.id,
    transcript_id: hit.transcript_id,
    title: hit.title,
    start_ms: hit.start_ms,
    end_ms: hit.end_ms,
    timestamp: hit.timestamp,
    speakers: hit.speakers,
    text: hit.text,
    quote: hit.text,
    citation: hit.citation,
    source_url: hit.link_kind === "source" ? hit.link : null,
    open_url: readerLink(hit.transcript_id, hit.start_ms),
  };
}

type Source = ReturnType<typeof toSource>;

// ---------------------------------------------------------------------------
// Chatbots and chats

const CHATBOT_KEY = "ms_desktop_chatbot";
const CHATS_KEY = "ms_desktop_chats";
const MODEL = "Qwen3.5-2B";

const DEFAULT_CHATBOT: ChatbotProfile = {
  id: "ask-my-transcripts",
  name: "Ask my transcripts",
  description: "Answers from the transcripts on this PC.",
  voice: "neutral",
  instructions: "",
  language: "auto",
  length: "normal",
  strictness: "balanced",
  starters: ["Where was it said?", "What did they say about pricing?"],
  libraries: [],
  is_default: true,
};

function loadChatbots(): ChatbotProfile[] {
  const parsed = load<ChatbotProfile[] | ChatbotProfile | null>(CHATBOT_KEY, null);
  if (Array.isArray(parsed) && parsed.length > 0) {
    return parsed.map((item) => ({ ...DEFAULT_CHATBOT, ...item, is_default: item.id === DEFAULT_CHATBOT.id }));
  }
  if (parsed && !Array.isArray(parsed)) {
    return [{ ...DEFAULT_CHATBOT, ...parsed }];
  }
  return [{ ...DEFAULT_CHATBOT }];
}

let chatbots: ChatbotProfile[] = loadChatbots();

function saveChatbots(next: ChatbotProfile[]) {
  const hasDefault = next.some((item) => item.id === DEFAULT_CHATBOT.id);
  chatbots = hasDefault ? next : [{ ...DEFAULT_CHATBOT }, ...next];
  save(CHATBOT_KEY, chatbots);
}

type StoredTurn = {
  id: string;
  conversation_id: string;
  question: string;
  answer: string;
  chatbot: string;
  citations: Source[];
  label: string;
  status: string;
  kind: string;
  created_at: string;
  /** Kept like the core's chat history (`ChatMessageView.badges`); older stored turns have none. */
  badges?: Badge[];
};

let chats: StoredTurn[] = load<StoredTurn[]>(CHATS_KEY, []).filter(
  (item) => item && typeof item.question === "string" && typeof item.conversation_id === "string",
);

function saveChats(next: StoredTurn[]) {
  chats = next;
  save(CHATS_KEY, next);
}

type Badge = { kind: string; detail: string; value: string | null };

/** Lane L3's `ChatDone`, with the flat UI fields its `finish_fields` fills. */
type Done = {
  request_id: string;
  kind: "answer" | "summary";
  status: string;
  text: string;
  conversation_id: string;
  chatbot_id: string;
  sources: Source[];
  cited: number[];
  closest: Source[];
  candidates: unknown[];
  label: string;
  model: string | null;
  confidence: string;
  low_confidence: boolean;
  badges: Badge[];
  language: string;
  error: string | null;
  answer: string;
  citations: Source[];
  refused: boolean;
  stopped: boolean;
  summary: boolean;
  flags: string[];
};

type DoneCore = Omit<Done, "answer" | "citations" | "refused" | "stopped" | "summary" | "flags">;

function finishFields(done: DoneCore): Done {
  const citations =
    done.status === "refused"
      ? []
      : done.cited.length === 0
        ? done.sources
        : done.cited
            .map((n) => done.sources.find((source) => source.n === n))
            .filter((source): source is Source => Boolean(source));
  return {
    ...done,
    answer: done.text,
    citations,
    refused: done.status === "refused",
    stopped: done.status === "stopped",
    summary: done.kind === "summary",
    flags: done.badges.map((badge) => badge.detail),
  };
}

type Running = {
  timers: ReturnType<typeof setTimeout>[];
  done: Done;
  sent: string;
  question: string;
  resolve: (done: Done) => void;
};
const running = new Map<string, Running>();

/** Delay between streamed words. Browser tests slow it down through localStorage to exercise Stop. */
function streamStepMs(): number {
  const value = Number(storage()?.getItem("ms_mock_stream_ms") ?? "");
  return Number.isFinite(value) && value > 0 ? value : 18;
}

function words(text: string): string[] {
  return text.match(/\S+\s*/g) ?? [];
}

function persist(done: Done, question: string) {
  saveChats([
    ...chats,
    {
      id: `${done.request_id}-turn`,
      conversation_id: done.conversation_id,
      question,
      answer: done.text,
      chatbot: done.chatbot_id,
      citations: done.citations,
      label: done.label,
      status: done.status,
      kind: done.kind,
      created_at: new Date().toISOString(),
      badges: done.badges,
    },
  ]);
}

/** Streams like lane L3: `chat://sources`, then `chat://delta` pieces, then `chat://done`. */
function stream(done: Done, question: string, progressSteps = 0): Promise<Done> {
  return new Promise((resolve) => {
    const requestId = done.request_id;
    const run: Running = { timers: [], done, sent: "", question, resolve };
    running.set(requestId, run);
    let delay = 20;
    if (done.sources.length > 0) {
      run.timers.push(
        setTimeout(
          () => mockEmit(EVENTS.chatSources, { request_id: requestId, sources: done.sources, confidence: done.confidence }),
          delay,
        ),
      );
    }
    for (let part = 1; part <= progressSteps; part += 1) {
      delay += 40;
      run.timers.push(
        setTimeout(
          () =>
            mockEmit(EVENTS.chatProgress, {
              request_id: requestId,
              kind: "summary_progress",
              text: `Part ${part} of ${progressSteps}`,
              done: part,
              total: progressSteps,
            }),
          delay,
        ),
      );
    }
    const step = streamStepMs();
    for (const word of words(done.text)) {
      delay += step;
      run.timers.push(
        setTimeout(() => {
          run.sent += word;
          mockEmit(EVENTS.chatDelta, { request_id: requestId, text: word });
        }, delay),
      );
    }
    run.timers.push(
      setTimeout(() => {
        running.delete(requestId);
        persist(done, question);
        mockEmit(EVENTS.chatDone, done);
        resolve(done);
      }, delay + 20),
    );
  });
}

function stopStream(requestId: string | null): boolean {
  const ids = requestId ? [requestId] : [...running.keys()];
  let stopped = false;
  for (const id of ids) {
    const run = running.get(id);
    if (!run) {
      continue;
    }
    run.timers.forEach(clearTimeout);
    running.delete(id);
    stopped = true;
    const done = finishFields({
      ...run.done,
      status: "stopped",
      text: run.sent,
      badges: [{ kind: "stopped", detail: "Stopped before the answer was complete.", value: null }],
    });
    persist(done, run.question);
    mockEmit(EVENTS.chatDone, done);
    run.resolve(done);
  }
  return stopped;
}

function hitAsSource(transcript: MockTranscript, segment: MockSegment): Source {
  return toSource(
    {
      id: `${transcript.id}-${segment.idx}`,
      transcript_id: transcript.id,
      title: transcript.title,
      timestamp: bracket(segment.start_ms),
      start_ms: segment.start_ms,
      end_ms: segment.end_ms,
      text: segment.text,
      speakers: segment.speaker ? [segment.speaker] : [],
      citation: `${transcript.title} @ ${bracket(segment.start_ms)}`,
      link: readerLink(transcript.id, segment.start_ms),
      link_kind: "reader",
      language: transcript.language,
      score: 1,
      bm25_rank: 1,
      matched: 1,
    },
    0,
  );
}

function ask(args: unknown): Promise<Done> {
  const question = (argString(args, "question") ?? "").trim();
  const requestId = argString(args, "request_id") ?? `ask-${Date.now()}`;
  const conversationId = argString(args, "conversation_id") ?? `conv-${requestId}`;
  const chatbotId = argString(args, "chatbot");
  const transcriptId = argString(args, "transcript_id");
  const bot = chatbots.find((item) => item.id === chatbotId) ?? chatbots[0] ?? DEFAULT_CHATBOT;
  const summary = arg<boolean>(args, "summary") === true || /summar|σύνοψ|περίληψ/i.test(question);
  const base = {
    request_id: requestId,
    kind: (summary ? "summary" : "answer") as Done["kind"],
    conversation_id: conversationId,
    chatbot_id: bot.id,
    cited: [] as number[],
    closest: [] as Source[],
    candidates: [] as unknown[],
    model: MODEL,
    low_confidence: false,
    badges: [] as Badge[],
    language: /[\u0370-\u03ff]/.test(question) ? "el" : "en",
    error: null,
  };
  if (!question) {
    return Promise.resolve(finishFields({ ...base, status: "empty", text: "", sources: [], label: "", confidence: "none" }));
  }
  if (noModel()) {
    // Like lane L3 with no answer model ready: no model call, the core's own sentence.
    return Promise.resolve(
      finishFields({
        ...base,
        status: "no_model",
        text: CORE_TEXT.noModel[isLanguage(base.language) ? base.language : "en"],
        sources: [],
        label: "",
        model: null,
        confidence: "none",
      } as DoneCore),
    );
  }
  if (summary) {
    const target = state.transcripts.find((item) => item.id === transcriptId) ?? state.transcripts[0];
    if (!target) {
      return Promise.resolve(
        finishFields({
          ...base,
          status: "empty",
          text: "Add transcripts before asking for a summary.",
          sources: [],
          label: "",
          confidence: "none",
        }),
      );
    }
    const first = target.segments.find((segment) => segment.start_ms != null) ?? target.segments[0];
    return stream(
      finishFields({
        ...base,
        status: "answered",
        text: `The ${target.title.toLowerCase()} keeps the words as they were said, and every answer shows where it was said. [1]`,
        sources: first ? [hitAsSource(target, first)] : [],
        cited: [1],
        label: `AI summary from ${MODEL} on this PC`,
        confidence: "medium",
      }),
      question,
      3,
    );
  }
  const hits = search({ query: question, library: argString(args, "library"), transcript_id: transcriptId }, 3);
  const pricing = /pric/i.test(question);
  const covered = hits.length > 0 || /said|kept|where|interview|talk/i.test(question);
  if (!covered) {
    return stream(
      finishFields({
        ...base,
        status: "refused",
        // The core answers in the question's language.
        text: CORE_TEXT.refusal[isLanguage(base.language) ? base.language : "en"],
        sources: [],
        closest: search({ query: "said" }, 2).map(toSource),
        label: "",
        confidence: "none",
      }),
      question,
    );
  }
  const fallback = search({ query: "every answer shows" }, 1);
  const cited = (hits.length > 0 && pricing ? hits : fallback.length > 0 ? fallback : hits).map(toSource);
  const low = bot.strictness === "balanced" && hits.length === 0;
  // Lane L3 adds `truncated` when the answer hits the length limit for this PC's model.
  const long = /\b(everything|in detail)\b|αναλυτικά/i.test(question);
  const badges = long
    ? [{ kind: "truncated", detail: "This answer reached the length limit on this PC and may be cut short.", value: null }]
    : [];
  return stream(
    finishFields({
      ...base,
      badges,
      status: "answered",
      text: pricing
        ? "Pricing stays the same for the first 1,000 people. [1]"
        : "The sample library says every answer shows where it was said. [1]",
      sources: cited,
      cited: [1],
      label: `AI answer from ${MODEL} on this PC`,
      confidence: low ? "low" : "medium",
      low_confidence: low,
    }),
    question,
  );
}

function conversations(chatbot: string | null) {
  const byConversation = new Map<string, StoredTurn[]>();
  for (const turn of chats) {
    if (chatbot && turn.chatbot !== chatbot) {
      continue;
    }
    byConversation.set(turn.conversation_id, [...(byConversation.get(turn.conversation_id) ?? []), turn]);
  }
  return [...byConversation.entries()]
    .map(([conversationId, turns]) => {
      const first = turns[0];
      const last = turns[turns.length - 1];
      return {
        id: conversationId,
        conversation_id: conversationId,
        title: first.question.slice(0, 60),
        question: first.question,
        answer: last.answer,
        chatbot: last.chatbot,
        citations: last.citations,
        label: last.label,
        status: last.status,
        kind: last.kind,
        created_at: first.created_at,
        updated_at: last.created_at,
      };
    })
    .reverse();
}

function latestConversation(args: unknown): string | undefined {
  return argString(args, "conversation_id") ?? chats[chats.length - 1]?.conversation_id;
}

function conversationMessages(conversationId: string | undefined) {
  return chats
    .filter((turn) => turn.conversation_id === conversationId)
    .flatMap((turn) => [
      { id: `${turn.id}-q`, conversation_id: turn.conversation_id, role: "user", text: turn.question },
      {
        id: `${turn.id}-a`,
        conversation_id: turn.conversation_id,
        role: "assistant",
        text: turn.answer,
        sources: turn.citations,
        citations: turn.citations,
        label: turn.label,
        status: turn.status,
        kind: turn.kind,
        confidence: "medium",
        badges: turn.badges ?? [],
        model: MODEL,
        created_at: turn.created_at,
      },
    ]);
}

function cleanTime(stamp: string): string {
  return stamp.replace(/^\[|\]$/g, "");
}

function copyAnswerText(conversationId: string | undefined): string {
  const turn = [...chats].reverse().find((item) => item.conversation_id === conversationId);
  if (!turn) {
    return "";
  }
  const lines = turn.citations.map((source) => `[${source.n}] ${source.title} @ ${cleanTime(source.timestamp)}`);
  return `${turn.answer}\n\n${lines.join("\n")}\n\n— AI-generated by ${MODEL} in MuteScroll Desktop from your transcripts. Check the cited timestamps.`;
}

// ---------------------------------------------------------------------------
// Components (owned by the Components screen; kept as before)

const SETTINGS_KEY = "ms_mock_settings";
/** Browser tests set this key to "1" to start the preview in safe mode (lane L5). */
const SAFE_MODE_KEY = "ms_mock_safe_mode";

/** Lane L5's `Settings`, plus the network and onboarding fields (G2). Kept across reloads like the core's catalog. */
function defaultSettings(): Settings {
  return {
    theme: "system",
    model: "starter",
    language: "en",
    advanced: false,
    proxy_mode: "system",
    proxy_url: null,
    models_dir: null,
    backup_schedule: "off",
    backup_folder: null,
    backup_last_at: null,
    download_limit_bps: null,
    offline: false,
    onboarded: false,
    onboarding_step: 0,
    update_checks: true,
    ask_on_metered: true,
    embed_on_battery: false,
  };
}

/**
 * Browser-test seeds for group SH (wave 3), each a localStorage key:
 * `ms_mock_update` = "ready" | "blocked" (an update banner; "blocked" with the fixed version
 * downloaded) | "blocked_check" (blocked, nothing downloaded yet), `ms_mock_webview2` = an old
 * WebView2 version, `ms_mock_notice` = "catalog_restored" | "corpus_rebuilding" | "moved",
 * `ms_mock_metered` = "1" (every download waits on a metered connection, as the core holds them),
 * `ms_mock_near_duplicate` = "1" (the next import looks like the sample transcript).
 */
const UPDATE_SEED_KEY = "ms_mock_update";
const WEBVIEW2_SEED_KEY = "ms_mock_webview2";
const NOTICE_SEED_KEY = "ms_mock_notice";
const METERED_SEED_KEY = "ms_mock_metered";
const NEAR_DUP_SEED_KEY = "ms_mock_near_duplicate";

function seed(key: string): string | null {
  return storage()?.getItem(key) ?? null;
}

let updateChecked: number | null = null;

export function mockUpdateStatus(): UpdateStatus {
  const which = seed(UPDATE_SEED_KEY);
  const ready = which === "ready" || which === "blocked";
  const blocked = which === "blocked" || which === "blocked_check";
  return {
    enabled: settings.update_checks !== false,
    off_reason: settings.offline ? "offline" : settings.update_checks === false ? "switched_off" : null,
    state: ready ? "ready" : updateChecked ? "up_to_date" : "idle",
    current_version: "0.1.0",
    last_check_at: updateChecked,
    version: ready ? "0.2.0" : null,
    notes_url: ready ? "https://mutescroll.xyz/desktop" : null,
    progress: ready ? 100 : null,
    blocked,
    error_kind: null,
    waits_for: null,
    previous_version: null,
  };
}

function mockSelfTest(): StartReport {
  const old = seed(WEBVIEW2_SEED_KEY);
  const webview2 = old ?? "159.0.4402.55";
  return {
    ok: !old,
    checks: [
      { id: "data", ok: true, ms: 1 },
      { id: "disk", ok: true, ms: 1 },
      { id: "assistants", ok: true, ms: 1 },
      old
        ? { id: "webview2", ok: false, kind: "webview2_old", detail: old, ms: 1 }
        : { id: "webview2", ok: true, ms: 1 },
    ],
    webview2_version: webview2,
    elapsed_ms: 12,
  };
}

function mockNotices(): AppNotices {
  const which = seed(NOTICE_SEED_KEY);
  storage()?.removeItem(NOTICE_SEED_KEY);
  return {
    integrity:
      which === "catalog_restored"
        ? { kind: "catalog_restored", backup_date: "2026-12-20" }
        : which === "corpus_rebuilding"
          ? { kind: "corpus_rebuilding", backup_date: null }
          : null,
    data_move:
      which === "moved"
        ? { ok: true, kind: null, from: "C:\\Users\\you\\AppData\\Local\\MuteScrollDesktop", to: "D:\\MuteScroll data", files: 42, bytes: 1_234_567, left_behind: 0, at: 1 }
        : null,
  };
}

let settings: Settings = { ...defaultSettings(), ...load<Partial<Settings>>(SETTINGS_KEY, {}) };

function settingsView(): Settings {
  const safe = storage()?.getItem(SAFE_MODE_KEY) === "1";
  return {
    ...settings,
    safe_mode: safe,
    safe_mode_banner: safe ? copyFor(settings.language ?? "en").safeModeFallback : null,
  };
}

/** `settings_set`: only known fields, validated like `apply_patch`; 0 clears the download limit. */
export function applySettingsPatch(current: Settings, args: unknown): Settings {
  const next = { ...current };
  const patch = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
  if (patch.theme === "system" || patch.theme === "light" || patch.theme === "dark") next.theme = patch.theme;
  if (patch.model === "starter" || patch.model === "larger") next.model = patch.model;
  if (isLanguage(patch.language)) next.language = patch.language;
  if (typeof patch.advanced === "boolean") next.advanced = patch.advanced;
  if (patch.proxy_mode === "system" || patch.proxy_mode === "none" || patch.proxy_mode === "manual") next.proxy_mode = patch.proxy_mode;
  if (typeof patch.proxy_url === "string") next.proxy_url = patch.proxy_url.trim() || null;
  if (typeof patch.models_dir === "string") next.models_dir = patch.models_dir.trim() || null;
  if (typeof patch.download_limit_bps === "number" && Number.isFinite(patch.download_limit_bps)) {
    next.download_limit_bps = patch.download_limit_bps > 0 ? Math.floor(patch.download_limit_bps) : null;
  }
  if (typeof patch.offline === "boolean") next.offline = patch.offline;
  if (typeof patch.onboarded === "boolean") next.onboarded = patch.onboarded;
  if (typeof patch.onboarding_step === "number" && Number.isInteger(patch.onboarding_step)) {
    next.onboarding_step = Math.min(Math.max(0, patch.onboarding_step), 2);
  }
  if (typeof patch.update_checks === "boolean") next.update_checks = patch.update_checks;
  if (typeof patch.ask_on_metered === "boolean") next.ask_on_metered = patch.ask_on_metered;
  if (typeof patch.embed_on_battery === "boolean") next.embed_on_battery = patch.embed_on_battery;
  return next;
}

const COMPONENTS_ROOT = "C:\\Users\\you\\AppData\\Local\\MuteScrollDesktop\\components";

type MockJob = {
  id: string;
  status: string;
  progress: number;
  received: number;
  total: number;
  name: string;
  purpose: string;
  role: string;
  version: string | null;
  model_name: string | null;
  license: string | null;
  source_host: string | null;
  folder: string | null;
  url: string | null;
};

/** Lane L2's rows: the built-in search row, then `resources/components.toml` (sizes in bytes). */
function freshJobs(): MockJob[] {
  return [
    {
      id: "search",
      status: "ready",
      progress: 100,
      received: 1,
      total: 1,
      name: "Keyword search",
      purpose: "Finds exact words in your transcripts. Works right away.",
      role: "search",
      version: null,
      model_name: null,
      license: null,
      source_host: null,
      folder: null,
      url: null,
    },
    {
      id: "runtime",
      status: "queued",
      progress: 0,
      received: 0,
      total: 31_011_026,
      name: "Answer engine",
      purpose: "Runs the search and answer models on this PC.",
      role: "runtime",
      version: "b13465",
      model_name: null,
      license: "MIT",
      source_host: "github.com",
      folder: `${COMPONENTS_ROOT}\\runtime\\llama-b13465`,
      url: "https://github.com/ggml-org/llama.cpp/releases/download/b13465/llama-b13465-bin-win-vulkan-x64.zip",
    },
    {
      id: "embed",
      status: "queued",
      progress: 0,
      received: 0,
      total: 309_855_456,
      name: "Meaning search",
      purpose: "Finds passages by meaning, not only by the words.",
      role: "embed",
      version: "embeddinggemma-2 Q8_0 @ 6ea3e3a",
      model_name: "EmbeddingGemma-2",
      license: "Apache-2.0",
      source_host: "huggingface.co",
      folder: `${COMPONENTS_ROOT}\\models`,
      url: "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/embeddinggemma-2-Q8_0.gguf",
    },
    {
      id: "answers",
      status: "queued",
      progress: 0,
      received: 0,
      total: 1_280_835_840,
      name: "Answer model · starter",
      purpose: "Writes short answers from your transcripts, with timestamps.",
      role: "chat",
      version: "Qwen3.5-2B Q4_K_M @ f6d5376",
      model_name: MODEL,
      license: "Apache-2.0",
      source_host: "huggingface.co",
      folder: `${COMPONENTS_ROOT}\\models`,
      url: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf",
    },
    {
      id: "rerank",
      status: "queued",
      progress: 0,
      received: 0,
      total: 164_358_208,
      name: "Better ranking",
      purpose: "Puts the closest passages first.",
      role: "rerank",
      version: "multilingual-reranker-small v1.2 Q8_0 @ a0e2e10",
      model_name: "multilingual-reranker-small",
      license: "Apache-2.0",
      source_host: "huggingface.co",
      folder: `${COMPONENTS_ROOT}\\models`,
      url: "https://huggingface.co/Q-P1NG/multilingual-reranker-small-GGUF/resolve/a0e2e10622415f99f31393a13e22c9fb53a2f08e/multilingual-reranker-small-v1.2-Q8_0.gguf",
    },
  ];
}

let jobs: MockJob[] = freshJobs();

function jobRow(job: MockJob): ComponentRow {
  // Like the core: a download resumed while offline mode is on waits with the `offline` kind.
  const offlineWait = job.status === "waiting" && settings.offline;
  return {
    // The preview starts every asked-for file at once, so nothing waits in a queue.
    in_queue: job.status === "downloading",
    ...job,
    role: job.role as ComponentRow["role"],
    speed_bps: job.status === "downloading" ? 12 * 1024 * 1024 : null,
    eta_secs: null,
    error: offlineWait ? "Offline mode is on." : null,
    error_kind: offlineWait ? "offline" : null,
  };
}

function snapshotJobs(): ComponentRow[] {
  const rows = jobs.map(jobRow);
  // Seed `ms_mock_metered`: like the core (manager.rs `hold_metered`), every download that is not
  // done waits on a metered connection until the person says yes (UX3-18).
  if (seed(METERED_SEED_KEY) === "1") {
    return rows.map((row) =>
      row.status !== "ready"
        ? {
            ...row,
            status: "waiting",
            speed_bps: null,
            error_kind: "metered",
            error: "Waiting for a connection that is not metered.",
          }
        : row,
    );
  }
  return rows;
}

/** Lane L2's `SystemProbe` for a 16 GB PC with one discrete graphics card. */
const PROBE: SystemProbe = {
  memory_gb: 16,
  search_ready: true,
  ram_total_mb: 16_384,
  ram_available_mb: 6_144,
  cpu_name: "AMD Ryzen 5 5600 6-Core Processor",
  physical_cores: 6,
  logical_cpus: 12,
  avx: true,
  avx2: true,
  avx512: false,
  gpus: [
    {
      name: "NVIDIA GeForce GTX 1660 SUPER",
      vendor_id: 0x10de,
      device_id: 0x21c4,
      dedicated_vram_mb: 6_144,
      budget_mb: 5_632,
      usage_mb: 512,
      driver_version: "32.0.15.6094",
      discrete: true,
      software: false,
    },
  ],
  tier: "t3",
  tier_reason: "A graphics card with 6 GB of its own memory runs answers.",
  chat_device: "gpu",
  free_disk_bytes: 44 * 1024 * 1024 * 1024,
  emulated: false,
  runtime_ready: false,
  embed_ready: false,
  answers_ready: false,
  answers_possible: true,
};

function findJob(id: string): MockJob {
  return jobs.find((job) => job.id === id) ?? jobs[0];
}

function tickDownloads() {
  jobs = jobs.map((job) => {
    if (job.status === "downloading" && settings.offline) {
      return { ...job, status: "waiting" };
    }
    if (job.status === "waiting" && !settings.offline) {
      return { ...job, status: "downloading" };
    }
    if (job.status === "downloading") {
      const received = Math.min(job.total, job.received + Math.ceil(job.total * 0.34));
      const progress = job.total === 0 ? 0 : Math.round((received * 100) / job.total);
      return {
        ...job,
        received,
        progress,
        status: received >= job.total ? "verifying" : "downloading",
      };
    }
    if (job.status === "verifying") {
      return { ...job, status: "ready", progress: 100, received: job.total };
    }
    return job;
  });
}

function asComponentId(args: unknown): string {
  return argString(args, "id") ?? "search";
}

/**
 * Browser tests set this key to "1" for a PC with no answer model ready (Download later, or the
 * download paused or failed): `chat_status` is not ready and `chat_ask` answers `no_model`.
 */
const NO_MODEL_KEY = "ms_mock_no_model";

/** Browser tests set this key to "1" for an app that has just started and still looks for its model. */
const STARTING_KEY = "ms_mock_starting";

function starting(): boolean {
  return storage()?.getItem(STARTING_KEY) === "1";
}

function noModel(): boolean {
  return storage()?.getItem(NO_MODEL_KEY) === "1";
}

/** Browser tests set this to search by meaning, with the first reading this many ms late. */
const QUICK_SEARCH_LATE_KEY = "ms_mock_quick_search_late_ms";

/** Browser tests list assistant ids here whose entry points at a helper that is gone (lane L4 `needs_repair`). */
const NEEDS_REPAIR_KEY = "ms_mock_needs_repair";

function needsRepair(): string[] {
  return load<string[]>(NEEDS_REPAIR_KEY, []).filter((item) => typeof item === "string");
}

// ---------------------------------------------------------------------------
// Connect

const BRIDGE = "%LOCALAPPDATA%\\MuteScrollDesktop\\bin\\mutescroll-desktop-mcp.exe";

const CODEX_BEFORE = '# My Codex settings\napproval_policy = "on-request"\n';

function previewFor(client: string): string {
  switch (client) {
    case "codex":
      return `[mcp_servers.mutescroll-library]\ncommand = "${BRIDGE}"\nargs = ["stdio", "--managed-by=mutescroll-desktop"]\nstartup_timeout_sec = 20\ntool_timeout_sec = 60`;
    case "cursor":
      return `"mutescroll-library": {\n  "type": "stdio",\n  "command": "${BRIDGE}",\n  "args": ["stdio", "--managed-by=mutescroll-desktop"]\n}`;
    case "vscode":
      return `vscode:mcp/install?{"name":"mutescroll-library","type":"stdio","command":"${BRIDGE}"}`;
    case "claude-desktop":
      return "mutescroll-desktop.mcpb";
    default:
      return `claude mcp add --scope user --transport stdio mutescroll-library -- "${BRIDGE}" stdio --managed-by=mutescroll-desktop`;
  }
}

// ---------------------------------------------------------------------------
// Dispatcher

function findLibrary(args: unknown): Library | undefined {
  const id = argString(args, "id");
  return state.libraries.find((item) => item.id === id);
}

export async function mockInvoke<T>(command: CommandName | OptionalCommandName, args?: unknown): Promise<T> {
  switch (command) {
    case "library_list":
      return state.libraries.map(libraryView) as T;
    case "library_create": {
      const name = (argString(args, "name") ?? "New library").trim() || "New library";
      let id = `lib-${slug(name)}`;
      while (state.libraries.some((library) => library.id === id)) {
        id = `${id}-2`;
      }
      const library: Library = { id, name, shared: true };
      state.libraries.push(library);
      commit();
      return libraryView(library) as T;
    }
    case "library_rename": {
      const library = findLibrary(args);
      const name = argString(args, "name");
      if (library && name && !library.is_default) {
        library.name = name.trim() || library.name;
        commit();
      }
      return (library ? libraryView(library) : null) as T;
    }
    case "library_delete": {
      const library = findLibrary(args);
      if (library?.is_default) {
        throw "All transcripts can't be deleted.";
      }
      if (library) {
        state.libraries = state.libraries.filter((item) => item.id !== library.id);
        for (const transcript of state.transcripts) {
          transcript.libraries = (transcript.libraries ?? []).filter((item) => item !== library.id);
        }
        commit();
      }
      // Like the core: the ids of transcripts that were deleted (none unless `delete_transcripts`).
      return [] as T;
    }
    case "library_set_shared": {
      const library = findLibrary(args) ?? state.libraries[0];
      const shared = arg<boolean>(args, "shared");
      if (library && typeof shared === "boolean") {
        library.shared = shared;
        commit();
      }
      return (library ? libraryView(library) : null) as T;
    }
    case "library_add_transcripts": {
      const library = findLibrary(args);
      const ids = arg<string[]>(args, "transcript_ids") ?? [];
      const remove = arg<boolean>(args, "remove") === true;
      if (library && !library.is_default) {
        for (const transcript of state.transcripts) {
          if (!ids.includes(transcript.id)) {
            continue;
          }
          const current = new Set(transcript.libraries ?? []);
          if (remove) {
            current.delete(library.id);
          } else {
            current.add(library.id);
          }
          transcript.libraries = [...current];
        }
        commit();
      }
      return (library ? libraryView(library) : null) as T;
    }
    case "transcript_list": {
      const libraryId = argString(args, "library");
      const library = libraryId ? state.libraries.find((item) => item.id === libraryId) : null;
      return state.transcripts.filter((item) => !library || inLibrary(item, library)).map(publicTranscript) as T;
    }
    case "import_files": {
      const paths = arg<string[]>(args, "paths") ?? arg<string[]>(args, "names") ?? [];
      const rows = importNames(
        paths.filter((item): item is string => typeof item === "string"),
        targetLibrary(args),
      );
      commit();
      return rows as T;
    }
    case "import_choose":
      return [] as T;
    case "import_paste": {
      const text = (argString(args, "text") ?? "").trim();
      if (!text) {
        return [] as T;
      }
      const segments = parseLines(text);
      const title = argString(args, "title") ?? titleFromText(text, "Pasted transcript");
      const row = upsert(
        {
          id: `paste-${slug(title)}`,
          title,
          language: /[\u0370-\u03ff]/.test(text) ? "el" : "en",
          timed: segments.some((segment) => segment.start_ms != null),
          segments,
        },
        "paste",
        targetLibrary(args),
      );
      commit();
      return [withNearDuplicate(row)] as T;
    }
    case "import_scan_downloads":
      return {
        files: [
          "C:\\Users\\you\\Downloads\\transcript-job_5f2c9a1e-8d3b-4c1a-9e7f-2b6d4a8c0e11.md",
          "C:\\Users\\you\\Downloads\\transcript-job_7a1b3c5d-2e4f-4a6b-8c9d-0e1f2a3b4c5d.srt",
        ],
      } as T;
    case "import_sample": {
      const rows = importSample();
      commit();
      return rows as T;
    }
    case "backup_create":
      return {
        cancelled: false,
        path: "C:\\Users\\you\\Documents\\MuteScroll backup.zip",
        transcripts: state.transcripts.length,
        bytes: 2048,
      } as T;
    case "backup_restore":
      return {
        cancelled: false,
        transcripts: state.transcripts.length,
        imported: 0,
        failed: [],
        catalog_restored: true,
        libraries: state.libraries.filter((item) => !item.is_default).length,
        titles: 0,
      } as T;
    case "backup_set_schedule":
      return { schedule: argString(args, "schedule") ?? "weekly", folder: null, last_at: null, cancelled: false } as T;
    case "assistants_set_allowed": {
      const allowed = arg<boolean>(args, "allowed");
      if (typeof allowed === "boolean") {
        state.allowAssistants = allowed;
        commit();
      }
      return state.allowAssistants as T;
    }
    case "assistants_decide_client": {
      const client = argString(args, "client");
      const allow = arg<boolean>(args, "allow");
      const answers = state.answers ?? {};
      const pending = new Set(mockPending());
      if (client && typeof allow === "boolean") {
        answers[client] = allow;
        pending.delete(client);
        state.answers = answers;
        savePending([...pending]);
        commit();
      }
      return { allowed: state.allowAssistants, pending: [...pending], clients: answers } as T;
    }
    case "transcript_get": {
      const found = state.transcripts.find((item) => item.id === argString(args, "id")) ?? state.transcripts[0];
      return publicTranscript(found ?? sampleTranscripts()[0]) as T;
    }
    case "transcript_update_meta": {
      const found = state.transcripts.find((item) => item.id === argString(args, "id"));
      const title = argString(args, "title");
      if (found && title) {
        found.title = title.trim() || found.title;
        commit();
      }
      return (found ? publicTranscript(found) : null) as T;
    }
    case "transcript_read": {
      const found = state.transcripts.find((item) => item.id === argString(args, "id")) ?? sampleTranscripts()[0];
      const segments = found.segments.map((segment) => ({
        ...segment,
        timestamp: segment.start_ms == null ? `¶ ${segment.idx + 1}, no timestamp` : bracket(segment.start_ms),
        time_quality: segment.start_ms == null ? "none" : "exact",
        uncertain_words: segment.uncertain_words ?? [],
      }));
      return {
        transcript: publicTranscript(found),
        segments,
        text: segments.map((segment) => `${segment.timestamp} ${segment.speaker ?? ""}: ${segment.text}`).join("\n"),
        truncated: false,
      } as T;
    }
    case "transcript_delete": {
      const id = argString(args, "id");
      const before = state.transcripts.length;
      state.transcripts = state.transcripts.filter((item) => item.id !== id);
      commit();
      return (state.transcripts.length < before) as T;
    }
    case "search_query": {
      const results = search(args, 20).map(({ matched: _matched, ...hit }) => hit);
      const late = Number(storage()?.getItem(QUICK_SEARCH_LATE_KEY) ?? 0);
      if (late > 0 && arg<boolean>(args, "rerank") === false) {
        await new Promise((resolve) => setTimeout(resolve, late));
      }
      return {
        results,
        confidence: results.length === 0 ? "none" : results[0].score === 1 ? "high" : "medium",
        search_mode: late > 0 ? "hybrid" : "keyword_only",
        rerank_mode: "none",
        note: results.length === 0 ? CORE_TEXT.noMatchNote : null,
        took_ms: 3,
      } as T;
    }
    case "chat_ask":
      return (await ask(args)) as T;
    case "chat_stop":
      return stopStream(argString(args, "request_id")) as T;
    case "chat_status":
      return {
        ready: !noModel() || starting(),
        starting: starting(),
        model: MODEL,
        label: `AI answer from ${MODEL} on this PC`,
        context_tokens: 8192,
        tier: "t2",
        running: running.keys().next().value ?? null,
        queued: 0,
      } as T;
    case "chat_delete": {
      const id = argString(args, "conversation_id");
      saveChats(id && arg<boolean>(args, "all") !== true ? chats.filter((item) => item.conversation_id !== id) : []);
      return true as T;
    }
    case "chat_list":
      return conversations(argString(args, "chatbot")) as T;
    case "chat_get":
      return conversationMessages(latestConversation(args)) as T;
    case "chat_export": {
      const id = latestConversation(args);
      return chats
        .filter((turn) => turn.conversation_id === id)
        .map((turn) => `## ${turn.question}\n\n${turn.answer}`)
        .join("\n\n") as T;
    }
    case "copy_answer":
      return copyAnswerText(latestConversation(args)) as T;
    case "copy_cited_passages": {
      const id = latestConversation(args);
      const turn = [...chats].reverse().find((item) => item.conversation_id === id);
      return (turn?.citations ?? [])
        .map((source) => `${source.timestamp} ${source.speakers[0] ?? ""}: ${source.quote} (${source.title})`)
        .join("\n") as T;
    }
    case "chatbot_list":
      return chatbots as T;
    case "chatbot_save": {
      const incoming = { ...((args && typeof args === "object" ? args : {}) as Partial<ChatbotProfile> & { profile?: unknown }) };
      delete incoming.profile;
      const id = incoming.id ?? `chatbot-${Date.now()}`;
      const existing = chatbots.find((item) => item.id === id);
      const next: ChatbotProfile = {
        ...(existing ?? { ...DEFAULT_CHATBOT, is_default: false }),
        ...incoming,
        id,
        instructions: (incoming.instructions ?? existing?.instructions ?? "").slice(0, 600),
        starters: (incoming.starters ?? existing?.starters ?? []).slice(0, 4),
        is_default: id === DEFAULT_CHATBOT.id,
      };
      next.warning = next.instructions.length > 400 ? "Long instructions leave less room for quoted lines on this PC." : null;
      saveChatbots(existing ? chatbots.map((item) => (item.id === id ? next : item)) : [...chatbots, next]);
      return next as T;
    }
    case "chatbot_delete": {
      const id = argString(args, "id") ?? chatbots[0]?.id;
      if (id === DEFAULT_CHATBOT.id) {
        saveChatbots(chatbots.map((item) => (item.id === id ? { ...DEFAULT_CHATBOT } : item)));
      } else {
        saveChatbots(chatbots.filter((item) => item.id !== id));
      }
      return (chatbots[0] ?? DEFAULT_CHATBOT) as T;
    }
    case "components_list": {
      tickDownloads();
      return snapshotJobs() as T;
    }
    case "components_start":
    case "components_resume": {
      // Like lane L2: without an id every component that is not ready is queued, and the answer-model row comes back.
      if (command === "components_start" && !argString(args, "id")) {
        for (const job of jobs) {
          if (job.id !== "search" && job.status !== "ready") {
            job.status = "downloading";
          }
        }
        return jobRow(findJob("answers")) as T;
      }
      const job = findJob(asComponentId(args));
      if (job.id !== "search") {
        job.status = "downloading";
        job.progress = job.progress || 0;
      }
      return jobRow(job) as T;
    }
    case "components_pause": {
      const job = findJob(asComponentId(args));
      if (job.status === "downloading") {
        job.status = "paused";
      }
      return jobRow(job) as T;
    }
    case "components_pause_all":
      for (const job of jobs) {
        if (job.status === "downloading" || job.status === "waiting") {
          job.status = "paused";
        }
      }
      return snapshotJobs() as T;
    case "components_verify": {
      const job = findJob(asComponentId(args));
      job.status = "ready";
      job.progress = 100;
      job.received = job.total;
      return jobRow(job) as T;
    }
    case "components_cancel": {
      const job = findJob(asComponentId(args));
      if (job.id !== "search") {
        job.status = "queued";
        job.progress = 0;
        job.received = 0;
      }
      return jobRow(job) as T;
    }
    case "components_remove":
    case "components_move":
    case "components_import_file":
      return jobRow(findJob(asComponentId(args))) as T;
    case "system_probe":
      return {
        ...PROBE,
        runtime_ready: findJob("runtime").status === "ready",
        embed_ready: findJob("embed").status === "ready",
        answers_ready: findJob("answers").status === "ready",
      } as T;
    case "app_take_screen":
      return null as T;
    case "runtime_status":
      return {
        embed: "ready",
        chat: "ready",
        chat_device: "gpu",
        chat_model: MODEL,
        embed_model: "EmbeddingGemma-2",
        message: null,
      } as T;
    case "settings_get":
      return settingsView() as T;
    case "settings_set": {
      settings = applySettingsPatch(settings, args);
      save(SETTINGS_KEY, settings);
      return settingsView() as T;
    }
    case "connect_detect":
      return [
        { id: "claude-code", label: "Claude Code", found: true },
        { id: "codex", label: "Codex", found: false },
        { id: "cursor", label: "Cursor", found: true },
        { id: "vscode", label: "VS Code", found: false },
        { id: "claude-desktop", label: "Claude Desktop", found: true },
      ].map((item) => ({
        ...item,
        connected: Boolean(state.connected[item.id]),
        needs_repair: needsRepair().includes(item.id),
        config: null,
      })) as T;
    case "connect_preview": {
      const client = argString(args, "client") ?? "claude-code";
      const method = client === "claude-code" ? "cli" : client === "codex" ? "file_merge" : client === "claude-desktop" ? "bundle" : "deeplink";
      return {
        client,
        label: client,
        summary: "",
        snippet: previewFor(client),
        path: client === "codex" ? "C:\\Users\\you\\.codex\\config.toml" : null,
        method,
        url: method === "deeplink" ? previewFor(client) : null,
        command: client === "claude-code" ? previewFor(client) : null,
        // Like lane L4: a file merge shows the whole file before and after (comments kept).
        before: client === "codex" ? CODEX_BEFORE : null,
        after: client === "codex" ? `${CODEX_BEFORE}\n${previewFor(client)}\n` : null,
        libraries: state.libraries.filter((item) => item.shared).map((item) => item.name),
      } as T;
    }
    case "connect_apply": {
      const client = argString(args, "client") ?? "claude-code";
      // Codex has an entry this app did not write: the first Connect asks before replacing it.
      if (client === "codex" && arg<boolean>(args, "replace_existing") !== true) {
        return {
          ok: false,
          client,
          message: "Codex already has an entry named mutescroll-library that this app did not add.",
          snippet: null,
          needs_restart: false,
          needs_confirm: true,
          path: "C:\\Users\\you\\.codex\\config.toml",
          backup: null,
          opened: null,
        } as T;
      }
      state.connected[client] = true;
      state.allowAssistants = true;
      save(
        NEEDS_REPAIR_KEY,
        needsRepair().filter((id) => id !== client),
      );
      state.log.unshift({ client, tool: null, at: new Date().toISOString(), allowed: true, query_len: null });
      commit();
      return {
        ok: true,
        client,
        message: null,
        snippet: null,
        needs_restart: client !== "cursor",
        needs_confirm: false,
        path: null,
        backup: null,
        opened: null,
      } as T;
    }
    case "connect_remove": {
      const client = argString(args, "client") ?? "claude-code";
      delete state.connected[client];
      commit();
      return { ok: true, client, message: null, snippet: null, needs_restart: true, needs_confirm: false } as T;
    }
    case "connect_selftest":
      return { ok: true, notes: ["The bridge answered on this PC."] } as T;
    case "connections_log":
      return state.log.map((row) => ({
        client: row.client,
        client_name: row.client,
        client_version: "",
        tool: row.tool ?? "",
        at: row.at ?? "",
        allowed: row.allowed ?? true,
        decision: row.allowed === false ? "deny" : "allow",
        result_count: 0,
        query_len: row.query_len ?? 0,
      })) as T;
    case "pack_export":
      return {
        cancelled: false,
        folder: "C:\\Users\\you\\Documents\\MuteScroll knowledge pack",
        files: ["README.md", "01-sample-interview.md"],
        transcripts: state.transcripts.length,
        words: 120,
        target: argString(args, "target") ?? "chatgpt_project",
      } as T;
    case "copy_cited": {
      const first = search(args, 3)[0];
      return (first
        ? { transcript_id: first.transcript_id, timestamp: first.timestamp, text: first.text }
        : { transcript_id: "sample-en", timestamp: "12:34", text: "Every answer shows where it was said." }) as T;
    }
    case "diag_create": {
      const report: DiagReport & { path: string } = {
        ok: true,
        notes: ["Search is ready.", "Diagnostics stay on this PC.", "report.txt (18 bytes)"],
        path: "C:\\Users\\you\\AppData\\Local\\MuteScrollDesktop\\diagnostics\\diagnostics.zip",
      };
      return report as T;
    }
    case "repair_verify":
    case "repair_rebuild_index":
    case "repair_restore_backup":
    case "repair_reset_settings":
    case "repair_safe_mode":
      return { ok: true } as T;
    case "open_external":
      return true as T;
    case "app_self_test":
      return mockSelfTest() as T;
    case "app_notices":
      return mockNotices() as T;
    case "update_status":
      return mockUpdateStatus() as T;
    case "update_check":
      updateChecked = Date.now();
      return mockUpdateStatus() as T;
    case "update_install": {
      // The preview cannot install: it says what an install would wait for.
      const status = mockUpdateStatus();
      return { ...status, error_kind: status.state === "ready" ? "other" : "nothing" } as T;
    }
    case "repair_remove_models":
      // Like the core: role kinds, named by the UI in its own language (UX3-06).
      return {
        ok: true,
        detail: "embed,chat,rerank",
        roles: ["embed", "chat", "rerank"],
        bytes: 1_755_049_504,
      } as T;
    case "repair_move_data":
      return { ok: true, kind: "restarting", detail: argString(args, "dir") ?? "D:\\MuteScroll data" } as T;
    case "repair_move_result":
      return null as T;
    case "repair_reinstall_previous":
      return { ok: true, kind: "opened_releases" } as T;
    case "components_allow_metered":
      storage()?.removeItem(METERED_SEED_KEY);
      return mockInvoke<T>("components_list");
    case "components_network":
      return {
        cost: seed(METERED_SEED_KEY) === "1" ? "metered" : "unmetered",
        ask_on_metered: settings.ask_on_metered !== false,
        metered_allowed: false,
        downloads_wait: seed(METERED_SEED_KEY) === "1",
      } as T;
    case "import_merge_duplicate": {
      const keep = argString(args, "keep");
      const found = state.transcripts.find((item) => item.id === keep) ?? state.transcripts[0];
      const drop = argString(args, "drop");
      if (drop && drop !== found?.id) {
        state.transcripts = state.transcripts.filter((item) => item.id !== drop);
        commit();
      }
      return found as T;
    }
    case "import_keep_both":
      return true as T;
    default: {
      const exhaustive: never = command;
      throw new Error(`No mock for ${String(exhaustive)}`);
    }
  }
}

export function mockedCommands(): readonly CommandName[] {
  return COMMANDS;
}

export function mockedOptionalCommands(): readonly OptionalCommandName[] {
  return OPTIONAL_COMMANDS;
}
