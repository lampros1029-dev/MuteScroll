import type {
  AnswerEvent,
  ChatbotProfile,
  Citation,
  ClientState,
  CommandName,
  ComponentState,
  DiagReport,
  Library,
  SearchHit,
  SearchQuery,
  SearchResponse,
  Segment,
  Settings,
  Transcript,
} from "./bindings";
import { COMMANDS } from "./bindings";

const libraries: Library[] = [{ id: "lib-all", name: "All transcripts", shared: true }];

let transcripts: Transcript[] = [];

const sampleTranscripts: Transcript[] = [
  { id: "sample-en", title: "Sample interview", language: "en" },
  { id: "sample-el", title: "Sample talk", language: "el" },
];

const sampleHits: SearchHit[] = [
  {
    id: "hit-1",
    transcript_id: "sample-en",
    timestamp: "12:34",
    text: "We kept the words as they were said.",
  },
  {
    id: "hit-2",
    transcript_id: "sample-en",
    timestamp: "18:02",
    text: "Every answer shows where it was said.",
  },
];

let settings: Settings = { theme: "system", model: "starter" };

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
};

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function loadChatbots(): ChatbotProfile[] {
  try {
    const raw = storage()?.getItem("ms_desktop_chatbot");
    if (!raw) {
      return [{ ...DEFAULT_CHATBOT }];
    }
    const parsed = JSON.parse(raw) as ChatbotProfile | ChatbotProfile[];
    if (Array.isArray(parsed) && parsed.length > 0) {
      return parsed.map((item) => ({ ...DEFAULT_CHATBOT, ...item }));
    }
    return [{ ...DEFAULT_CHATBOT, ...(parsed as Partial<ChatbotProfile>) }];
  } catch {
    return [{ ...DEFAULT_CHATBOT }];
  }
}

function saveChatbots(next: ChatbotProfile[]) {
  chatbots = next.length > 0 ? next : [{ ...DEFAULT_CHATBOT }];
  chatbot = chatbots[0] ?? { ...DEFAULT_CHATBOT };
  try {
    storage()?.setItem("ms_desktop_chatbot", JSON.stringify(chatbots));
  } catch {
    // Preview still keeps the in-memory profiles.
  }
}

let chatbots: ChatbotProfile[] = loadChatbots();
let chatbot: ChatbotProfile = chatbots[0] ?? { ...DEFAULT_CHATBOT };

type ChatTurn = {
  question: string;
  answer: string;
};

function loadChats(): ChatTurn[] {
  try {
    const raw = storage()?.getItem("ms_desktop_chats");
    if (!raw) {
      return [];
    }
    const parsed = JSON.parse(raw) as ChatTurn[];
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function saveChats(next: ChatTurn[]) {
  chats = next;
  try {
    storage()?.setItem("ms_desktop_chats", JSON.stringify(next));
  } catch {
    // Preview still keeps the in-memory chat list.
  }
}

let chats: ChatTurn[] = loadChats();

type MockJob = {
  id: string;
  status: string;
  progress: number;
  received: number;
  total: number;
};

let jobs: MockJob[] = [
  { id: "search", status: "ready", progress: 100, received: 1, total: 1 },
  { id: "embed", status: "queued", progress: 0, received: 0, total: 100 },
  { id: "answers", status: "queued", progress: 0, received: 0, total: 100 },
];

function snapshotJobs(): ComponentState[] {
  return jobs.map((job) => ({
    id: job.id,
    status: job.status,
    progress: job.progress,
    received: job.received,
    total: job.total,
  }));
}

function findJob(id: string): MockJob {
  return jobs.find((job) => job.id === id) ?? jobs[0];
}

function tickDownloads() {
  jobs = jobs.map((job) => {
    if (job.status === "downloading") {
      const received = Math.min(job.total, job.received + 34);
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

function asFiles(args: unknown): string[] {
  if (!args || typeof args !== "object") {
    return [];
  }
  const names = (args as { names?: unknown }).names;
  if (!Array.isArray(names)) {
    return [];
  }
  return names.filter((name): name is string => typeof name === "string");
}

function asQuery(args: unknown): SearchQuery {
  if (!args || typeof args !== "object") {
    return { query: "", library: null };
  }
  const query = (args as { query?: unknown }).query;
  return {
    query: typeof query === "string" ? query : "",
    library: null,
  };
}

function asComponentId(args: unknown): string {
  if (!args || typeof args !== "object") {
    return "search";
  }
  const id = (args as { id?: unknown }).id;
  return typeof id === "string" && id ? id : "search";
}

function asQuestion(args: unknown): string {
  if (!args || typeof args !== "object") {
    return "";
  }
  const question = (args as { question?: unknown }).question;
  return typeof question === "string" ? question : "";
}

export async function mockInvoke<T>(command: CommandName, args?: unknown): Promise<T> {
  switch (command) {
    case "library_list":
      return libraries as T;
    case "library_create":
    case "library_rename":
    case "library_delete":
    case "library_set_shared":
      return libraries[0] as T;
    case "import_files": {
      const names = asFiles(args);
      const added = names.map((name, index) => ({
        id: `file-${index}-${name}`,
        title: name,
        language: null,
      }));
      transcripts = [...transcripts, ...added];
      return added as T;
    }
    case "import_paste": {
      const text =
        args && typeof args === "object" && typeof (args as { text?: unknown }).text === "string"
          ? (args as { text: string }).text.trim()
          : "";
      if (!text) {
        return [] as T;
      }
      const added = [{ id: `paste-${transcripts.length + 1}`, title: "Pasted transcript", language: null }];
      transcripts = [...transcripts, ...added];
      return added as T;
    }
    case "import_scan_downloads":
      return sampleTranscripts as T;
    case "backup_create":
    case "backup_restore":
    case "backup_set_schedule":
      return { ok: true } as T;
    case "assistants_set_allowed":
    case "assistants_decide_client":
      return { allowed: false } as T;
    case "transcript_get":
    case "transcript_update_meta":
      return (transcripts[0] ?? sampleTranscripts[0]) as T;
    case "transcript_read": {
      const segments: Segment[] = [
        {
          idx: 0,
          start_ms: 754000,
          end_ms: 758000,
          speaker: "Speaker 1",
          text: "We kept the words as they were said.",
        },
        {
          idx: 1,
          start_ms: 1082000,
          end_ms: 1086000,
          speaker: "Speaker 1",
          text: "Every answer shows where it was said.",
        },
      ];
      return segments as T;
    }
    case "transcript_delete":
      return { ok: true } as T;
    case "search_query": {
      const { query } = asQuery(args);
      const needle = query.trim().toLowerCase();
      const results = needle
        ? sampleHits.filter((hit) => `${hit.text} ${hit.timestamp}`.toLowerCase().includes(needle))
        : [];
      const response: SearchResponse = {
        results,
        confidence: results.length === 0 ? "none" : "medium",
        search_mode: "keyword",
      };
      return response as T;
    }
    case "chat_ask": {
      const question = asQuestion(args);
      const summary = /summar/i.test(question);
      const covered = /said|kept|where|pricing|summar|interview|talk/i.test(question);
      const citation: Citation = {
        transcript_id: "sample-en",
        timestamp: "18:02",
        text: "Every answer shows where it was said.",
      };
      const answer = !question
        ? "Ask a question after you add transcripts."
        : summary
          ? "The sample interview keeps the words as they were said, and every answer shows where it was said."
          : covered
            ? "The sample library says every answer shows where it was said."
            : "Your transcripts don't cover this.";
      const events: AnswerEvent[] = [
        { kind: "status", text: "Looking through your transcripts." },
        { kind: "answer", text: answer },
        {
          kind: "label",
          text: summary
            ? "Whole-transcript summary from the model on this PC."
            : "Answer from the starter model on this PC",
        },
      ];
      if (covered || summary) {
        events.push({ kind: "citation", text: JSON.stringify(citation) });
      }
      if (question) {
        saveChats([...chats, { question, answer }]);
      }
      return events as T;
    }
    case "chat_stop":
      return { ok: true } as T;
    case "chat_delete":
      saveChats([]);
      return { ok: true } as T;
    case "chat_list":
    case "chat_get":
      return chats as T;
    case "chat_export":
      return chats.map((turn) => `${turn.question}\n${turn.answer}`).join("\n\n") as T;
    case "chatbot_list":
      return chatbots as T;
    case "chatbot_save": {
      if (args && typeof args === "object") {
        const incoming = args as Partial<ChatbotProfile>;
        const id = incoming.id ?? chatbot.id;
        const existing = chatbots.find((item) => item.id === id);
        const next = { ...(existing ?? DEFAULT_CHATBOT), ...incoming, id };
        const others = chatbots.filter((item) => item.id !== id);
        saveChatbots([next, ...others]);
        return next as T;
      }
      return chatbot as T;
    }
    case "chatbot_delete": {
      const id =
        args && typeof args === "object" && typeof (args as { id?: unknown }).id === "string"
          ? (args as { id: string }).id
          : chatbot.id;
      const remaining = chatbots.filter((item) => item.id !== id);
      saveChatbots(remaining.length > 0 ? remaining : [{ ...DEFAULT_CHATBOT }]);
      return chatbot as T;
    }
    case "components_list": {
      tickDownloads();
      return snapshotJobs() as T;
    }
    case "components_start":
    case "components_resume": {
      const job = findJob(asComponentId(args));
      if (job.id !== "search") {
        job.status = "downloading";
        job.progress = job.progress || 0;
      }
      return { ...job } as T;
    }
    case "components_pause": {
      const job = findJob(asComponentId(args));
      if (job.status === "downloading") {
        job.status = "paused";
      }
      return { ...job } as T;
    }
    case "components_verify": {
      const job = findJob(asComponentId(args));
      job.status = "ready";
      job.progress = 100;
      return { ...job } as T;
    }
    case "components_cancel": {
      const job = findJob(asComponentId(args));
      if (job.id !== "search") {
        job.status = "queued";
        job.progress = 0;
        job.received = 0;
      }
      return { ...job } as T;
    }
    case "components_remove":
    case "components_move":
    case "components_import_file":
      return { ...findJob(asComponentId(args)) } as T;
    case "system_probe":
      return { memory_gb: 16, search_ready: true } as T;
    case "settings_get":
      return settings as T;
    case "settings_set": {
      if (args && typeof args === "object") {
        const next = args as Partial<Settings>;
        settings = {
          theme: next.theme ?? settings.theme,
          model: next.model ?? settings.model,
        };
      }
      return settings as T;
    }
    case "connect_detect":
      return [
        { id: "claude", found: true },
        { id: "codex", found: false },
        { id: "cursor", found: true },
        { id: "vscode", found: false },
      ] as T;
    case "connect_preview":
    case "connect_apply":
    case "connect_remove":
      return [] as T;
    case "connect_selftest":
      return { ok: true } as T;
    case "connections_log": {
      const clients: ClientState[] = [];
      return clients as T;
    }
    case "pack_export":
      return { ok: true } as T;
    case "copy_cited": {
      const citation: Citation = {
        transcript_id: "sample-en",
        timestamp: "12:34",
        text: "Every answer shows where it was said.",
      };
      return citation as T;
    }
    case "diag_create": {
      const report: DiagReport = {
        ok: true,
        notes: ["Search is ready.", "Diagnostics stay on this PC.", "report.txt (18 bytes)"],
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
      return { ok: true } as T;
    default: {
      const exhaustive: never = command;
      throw new Error(`No mock for ${exhaustive}`);
    }
  }
}

export function mockedCommands(): readonly CommandName[] {
  return COMMANDS;
}
