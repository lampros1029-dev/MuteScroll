/**
 * IPC contract between the UI and the Rust core.
 * Command names match `src-tauri/src/main.rs`. Field names match
 * `crates/msd-types/src/api.rs` (snake_case). Optional fields are the ones the
 * Rust lanes add as they fill command bodies; `adapters.ts` reads every result
 * defensively so the UI keeps working while those bodies change.
 */
import type { Language } from "../languages";

export type NotImplemented = { command: string };

export type Library = {
  id: string;
  name: string;
  shared: boolean;
  transcript_count?: number;
  total_ms?: number | null;
  languages?: string[];
  updated_at?: string | null;
  transcript_ids?: string[];
  is_sample?: boolean;
  /** "All transcripts": every transcript is in it and it cannot be deleted (lane L1). */
  is_default?: boolean;
};

export type TranscriptStatus = "ready" | "embedding" | "needs_title" | "failed";

export type Transcript = {
  id: string;
  title: string;
  language: string | null;
  creator?: string | null;
  duration_ms?: number | null;
  source_url?: string | null;
  method?: string | null;
  job_id?: string | null;
  added_at?: string | null;
  libraries?: string[];
  passages?: number;
  status?: TranscriptStatus;
  status_progress?: number | null;
  timed?: boolean;
  injection_flag?: boolean;
  is_sample?: boolean;
};

export type UncertainSpan = {
  text: string;
  reason?: string;
};

export type Segment = {
  idx: number;
  start_ms: number | null;
  end_ms: number | null;
  speaker: string | null;
  text: string;
  uncertain?: UncertainSpan[];
};

export type ImportOutcome = "added" | "updated" | "duplicate" | "rejected";

export type ImportItem = {
  file: string;
  outcome: ImportOutcome;
  transcript: Transcript | null;
  reason: string | null;
  passages: number | null;
  /** Group EN: stable kind of a rejection (`k_importReason_<kind>` in the copy catalogs). */
  reason_kind?: string | null;
  /** Group EN: the file looks like a transcript already in the library ("Merge them?"). */
  near_duplicate?: NearDuplicate | null;
  /** The core replaced an existing transcript with this richer copy (verdict `upgraded`). */
  upgraded?: boolean;
};

/** Group EN (`msd_types::api::NearDuplicate`): MinHash similarity 0.85–1.0. */
export type NearDuplicate = {
  transcript_id: string;
  title: string;
  similarity: number;
};

export type ImportReport = {
  items: ImportItem[];
};

export type DownloadsScan = {
  files: string[];
};

export type SearchQuery = {
  query: string;
  library: string | null;
  language?: string | null;
  transcript_id?: string | null;
  limit?: number;
};

export type SearchHit = {
  id: string;
  transcript_id: string;
  timestamp: string;
  text: string;
  title?: string;
  start_ms?: number | null;
  end_ms?: number | null;
  speaker?: string | null;
  source_url?: string | null;
  deep_link?: string | null;
  score?: number | null;
  bm25_rank?: number | null;
  dense_rank?: number | null;
  rerank_score?: number | null;
  library_ids?: string[];
  language?: string | null;
};

export type Confidence = "high" | "medium" | "low" | "none";

export type SearchResponse = {
  results: SearchHit[];
  confidence: string;
  search_mode: string;
  note?: string | null;
  /** `on` when the reranker ordered the results, `fast mode` when it could not, else `none`. */
  rerank_mode?: string;
  /** With confidence `none` only: up to 3 closest passages, for the person to judge. */
  closest?: SearchHit[];
};

export type Citation = {
  transcript_id: string;
  timestamp: string;
  text: string;
  n?: number;
  title?: string;
  start_ms?: number | null;
  end_ms?: number | null;
  source_url?: string | null;
  deep_link?: string | null;
  /** The whole passage window the model read, when `text` is only the cited lines. */
  context?: string;
};

export type AnswerEvent = {
  kind: string;
  text: string | null;
};

/** Arguments the UI sends to `chat_ask`. Extra keys are ignored by Tauri. */
export type ChatAskArgs = {
  question: string;
  chatbot: string | null;
  library: string | null;
  transcript_id: string | null;
  request_id: string;
  summary: boolean;
  /** The `conversation_id` from the last `chat://done`, so a follow-up keeps its history; null starts a new chat. */
  conversation_id?: string | null;
};

/** Payload of the `chat://delta` event. */
export type ChatDelta = {
  request_id?: string;
  text: string;
};

export type AnswerBadge = {
  /** `missing_source`, `number_not_found`, `number_other_source`, `unsupported`,
   * `language_mismatch`, `low_confidence`, `stopped`, `timeout`, `truncated`. */
  kind: string;
  detail: string;
  value: string | null;
};

/** Payload of the `chat://done` event, and the `chat_ask` result (lane L3 `ChatDone`). */
export type ChatDone = {
  request_id?: string;
  answer?: string;
  citations: Citation[];
  label?: string | null;
  confidence?: string | null;
  refused?: boolean;
  stopped?: boolean;
  summary?: boolean;
  flags?: string[];
  badges?: AnswerBadge[];
  error?: string | null;
  /** `answered`, `refused`, `stopped`, `timeout`, `no_model`, `pick_transcript`, `empty`, `failed`. */
  status?: string;
  conversation_id?: string | null;
  /** Refusals: up to 3 closest passages (low confidence). */
  closest?: Citation[];
  /** `pick_transcript`: the transcripts a summary request could mean. */
  candidates?: Transcript[];
  low_confidence?: boolean;
  /** `answer` or `summary`. */
  kind?: string;
  /** The answer text (`answer` repeats it). */
  text?: string;
  /** Every source the model read, numbered as cited. */
  sources?: Citation[];
  /** Source numbers the answer cites, in order of first use. */
  cited?: number[];
  /** Code of the language the answer is written in (`en`, `el`, `es`, …). */
  language?: string | null;
  /** Answer model name, when a model wrote the text. */
  model?: string | null;
  /** The chat profile that answered. */
  chatbot_id?: string | null;
};

/** Payload of the `chat://progress` event (whole-transcript summaries). */
export type ChatProgress = {
  request_id?: string;
  done: number;
  total: number;
};

export type ChatTurn = {
  id?: string;
  conversation_id?: string | null;
  label?: string | null;
  question: string;
  answer: string;
  chatbot?: string | null;
  citations?: Citation[];
  created_at?: string | null;
};

export type ComponentState = {
  id: string;
  status: string;
  progress?: number | null;
  received?: number;
  total?: number;
};

export type ChatbotVoice = "neutral" | "coach" | "teacher" | "researcher";

export type ChatbotProfile = {
  id: string;
  name: string;
  description: string;
  voice: ChatbotVoice;
  instructions: string;
  language: "auto" | Language;
  length: "short" | "normal" | "detailed";
  strictness: "strict" | "balanced";
  starters: string[];
  libraries?: string[];
  is_default?: boolean;
  /** Core's note when the instructions are long for this PC's model. */
  warning?: string | null;
};

export type ClientState = {
  id: string;
  connected: boolean;
};

export type ConnectionLogEntry = {
  client: string;
  tool: string | null;
  at: string | null;
  allowed: boolean | null;
  query_len: number | null;
};

export type DetectedClient = {
  id: string;
  found: boolean;
  connected?: boolean;
  /** Lane L4: display name from the core. */
  label?: string;
  /** Lane L4: our entry points at a helper that is gone; Connect again fixes it. */
  needs_repair?: boolean;
};

export type ConnectPreview = {
  summary: string;
  snippet: string | null;
  path: string | null;
  method: string | null;
  /** Lane L4: install link the assistant opens (`cursor://…`, `vscode:mcp/install?…`). */
  url?: string | null;
  /** Lane L4: the command Connect runs (Claude Code, Codex). */
  command?: string | null;
  /** Lane L4: the whole settings file before and after a file merge, when it could be read. */
  before?: string | null;
  after?: string | null;
  /** Lane L4: names of the libraries the assistant will see. */
  libraries?: string[];
};

export type ConnectResult = {
  ok: boolean;
  /** The core's English text; the UI shows `k_connect_<message_kind>` in its own language. */
  message: string | null;
  /** What happened, as a stable id (`restart`, `removed`, `read_only`, ...; R3-M3). */
  message_kind?: string | null;
  /** The file `message_kind` names (`read_only`, `foreign_entry`). */
  message_path?: string | null;
  snippet: string | null;
  needs_restart: boolean;
  /** An entry named `mutescroll-library` exists that this app did not write (lane L4). */
  needs_confirm?: boolean;
  path?: string | null;
  /** Link or file the app opened for the assistant's own install flow. */
  opened?: string | null;
};

/** `assistants_decide_client` result (lane L4): the switch, waiting client names, answers. */
export type AssistantsState = {
  allowed: boolean;
  pending: string[];
  clients: Record<string, boolean>;
};

export type SelfTestResult = {
  ok: boolean;
  notes: string[];
};

export type DiagReport = {
  ok: boolean;
  notes: string[];
  /** Full path of the diagnostics zip `diag_create` wrote (stays on this PC). */
  path?: string | null;
};

export type Settings = {
  theme: "system" | "light" | "dark";
  model: "starter" | "larger";
  language?: Language;
  advanced?: boolean;
  proxy_mode?: "system" | "none" | "manual";
  proxy_url?: string | null;
  models_dir?: string | null;
  backup_schedule?: string;
  backup_folder?: string | null;
  backup_last_at?: number | null;
  /** Lane L5: this run is in safe mode (no GPU, no chat autoload, no background embedding). */
  safe_mode?: boolean;
  /** Lane L5: the safe-mode banner in the app's language, while `safe_mode` is on. */
  safe_mode_banner?: string | null;
  /** Download speed cap in bytes per second; null means no cap (`settings_set` takes 0 to clear it, at least 64 KB/s). */
  download_limit_bps?: number | null;
  /** Offline mode: downloads do not start and running ones pause. */
  offline?: boolean;
  /** First-start onboarding finished (localStorage stays the fallback). */
  onboarded?: boolean;
  /** Onboarding step to resume at, 0 to 2. */
  onboarding_step?: number;
  /** Group SH: "Check for updates automatically" (on by default, D21). */
  update_checks?: boolean;
  /** Group RT: ask before downloading on a metered connection (default on). */
  ask_on_metered?: boolean;
  /** Group RT: keep background embedding on battery (default off). */
  embed_on_battery?: boolean;
};

/** `backup_restore` / `repair_restore_backup` result (msd-types `RestoreOutcome`). */
export type RestoreOutcome = {
  cancelled: boolean;
  transcripts?: number;
  imported?: number;
  failed?: string[];
  catalog_restored?: boolean;
  /** Lane L5: user libraries brought back, with their sharing switches and members. */
  libraries?: number;
  /** Titles renamed in the app that came back with the backup. */
  titles?: number;
};

export const COMMANDS = [
  "library_list",
  "library_create",
  "library_rename",
  "library_delete",
  "library_set_shared",
  "import_files",
  "import_paste",
  "import_scan_downloads",
  "backup_create",
  "backup_restore",
  "backup_set_schedule",
  "assistants_set_allowed",
  "assistants_decide_client",
  "transcript_get",
  "transcript_update_meta",
  "transcript_read",
  "transcript_delete",
  "search_query",
  "chat_ask",
  "chat_stop",
  "chat_list",
  "chat_get",
  "chat_delete",
  "chat_export",
  "chatbot_list",
  "chatbot_save",
  "chatbot_delete",
  "components_list",
  "components_start",
  "components_pause",
  "components_pause_all",
  "components_resume",
  "components_cancel",
  "components_verify",
  "components_remove",
  "components_move",
  "components_import_file",
  "system_probe",
  "settings_get",
  "settings_set",
  "connect_detect",
  "connect_preview",
  "connect_apply",
  "connect_remove",
  "connect_selftest",
  "connections_log",
  "pack_export",
  "copy_cited",
  "diag_create",
  "repair_verify",
  "repair_rebuild_index",
  "repair_restore_backup",
  "repair_reset_settings",
  "repair_safe_mode",
  "open_external",
] as const;

export type CommandName = (typeof COMMANDS)[number];

/**
 * Lane L3: `chat_status` result. The Rust side also registers `chat_status`, `copy_answer`
 * (answer + citation lines + AI footer) and `copy_cited_passages` (verbatim timestamped lines);
 * add them to COMMANDS together with their mock cases (the mock switch is exhaustive).
 */
export type ChatModelStatus = {
  ready: boolean;
  /** The app has just started: a question waits for the model, if one is installed. */
  starting: boolean;
  model: string | null;
  label: string | null;
  context_tokens: number | null;
  tier: string | null;
  running: string | null;
  queued: number;
};

/**
 * Commands the UI may call that are not in the Phase 1 frozen list. Lanes add
 * them by appending a path to `generate_handler!`. The UI calls them through
 * `invokeOptional`, which falls back when the command is not registered yet.
 */
export const OPTIONAL_COMMANDS = [
  "transcript_list",
  "library_add_transcripts",
  "import_sample",
  "import_choose",
  "chat_status",
  "copy_answer",
  "copy_cited_passages",
  "runtime_status",
  /** Lane L5: the screen the app was opened for ("connect" after the approval notice), once. */
  "app_take_screen",
  /** Group SH (wave 3): the start self-test, one-time notices, updates and the new Repair actions. */
  "app_self_test",
  "app_notices",
  "update_status",
  "update_check",
  "update_install",
  "repair_remove_models",
  "repair_move_data",
  "repair_move_result",
  "repair_reinstall_previous",
  /** Group RT: "Download now" on a metered connection, and the connection's cost. */
  "components_allow_metered",
  "components_network",
  /** Group EN: the near-duplicate prompt. */
  "import_merge_duplicate",
  "import_keep_both",
] as const;

export type OptionalCommandName = (typeof OPTIONAL_COMMANDS)[number];

/** Tauri events the UI listens to. */
export const EVENTS = {
  chatDelta: "chat://delta",
  chatDone: "chat://done",
  chatProgress: "chat://progress",
  chatSources: "chat://sources",
  chatStatus: "chat://status",
  appNavigate: "app://navigate",
  /** Lane L5: open a screen in a page that is already running (payload "connect"). */
  appScreen: "app://screen",
  /** Lane L4: an assistant asked to search; the payload is its client name. */
  assistantsPending: "assistants://pending",
  importProgress: "import://progress",
  componentsProgress: "components://progress",
  /** Group SH: the update status changed (payload `UpdateStatus`). */
  appUpdate: "app://update",
} as const;

export type EventName = (typeof EVENTS)[keyof typeof EVENTS];

/**
 * Lane L2 (runtime). `components_*` rows carry these optional fields (Rust `ComponentState`),
 * the `components://progress` event carries `ComponentProgress`, `system_probe` returns
 * `SystemProbe`, and the optional `runtime_status` command returns `RuntimeStatus`.
 * Extra command arguments: `components_move { id, dir }` moves every component to `dir`;
 * `components_import_file { id, path }` accepts a file only if its SHA-256 matches;
 * `components_start` without `id` queues every component; `repair_restore_backup { file? }`.
 */
export type ComponentRow = ComponentState & {
  name?: string | null;
  purpose?: string | null;
  role?: "runtime" | "embed" | "chat" | "rerank" | "search" | null;
  version?: string | null;
  model_name?: string | null;
  license?: string | null;
  source_host?: string | null;
  speed_bps?: number | null;
  /** Present only after 5 s of measured throughput. */
  eta_secs?: number | null;
  error?: string | null;
  folder?: string | null;
  /** `offline`, `network`, `disk_full`, `hash_mismatch`, `installed_damaged`, `source_failed`, `io`, `other`. */
  error_kind?: string | null;
  /** First download address. */
  url?: string | null;
  /** Downloading or waiting its turn; false for a `queued` row nobody asked for. */
  in_queue?: boolean | null;
};

export type ComponentProgress = {
  id: string;
  /** queued, downloading, verifying, ready, paused, waiting, failed */
  status: string;
  received: number;
  total: number;
  progress?: number | null;
  speed_bps?: number | null;
  eta_secs?: number | null;
  error?: string | null;
  error_kind?: string | null;
};

export type GpuInfo = {
  name: string;
  vendor_id: number;
  device_id: number;
  dedicated_vram_mb: number;
  budget_mb?: number | null;
  usage_mb?: number | null;
  /** Group RT: the DXGI driver version (a.b.c.d). */
  driver_version?: string | null;
  discrete: boolean;
  software: boolean;
};

export type SystemProbe = {
  memory_gb: number;
  search_ready: boolean;
  ram_total_mb: number;
  ram_available_mb: number;
  cpu_name: string;
  physical_cores: number;
  logical_cpus: number;
  avx: boolean;
  avx2: boolean;
  avx512: boolean;
  gpus: GpuInfo[];
  /** t0 search only, t1 lite, t2 standard, t3 GPU */
  tier: "t0" | "t1" | "t2" | "t3";
  tier_reason: string;
  /** Where answers run: "gpu" or "cpu". */
  chat_device: string;
  free_disk_bytes?: number | null;
  emulated: boolean;
  runtime_ready: boolean;
  embed_ready: boolean;
  answers_ready: boolean;
  /** False when this PC has too little memory for any answer model: search only. */
  answers_possible: boolean;
};

export type RuntimeStatus = {
  /** stopped, waiting, starting, ready, failed, search-only */
  embed: string;
  chat: string;
  chat_device: string;
  chat_model?: string | null;
  embed_model?: string | null;
  message?: string | null;
  /** Stable kind of `message` (`low_memory`, `missing_vc_runtime`, …); the UI shows `k_runtime_<kind>`. */
  message_kind?: string | null;
};

/** Group SH: `update_status` / `update_check` / `update_install` and the `app://update` event. */
export type UpdateStatus = {
  enabled: boolean;
  /** `unsigned_build` (D16), `offline`, `safe_mode`, `switched_off`. */
  off_reason: string | null;
  /** `idle`, `checking`, `up_to_date`, `not_yet`, `downloading`, `ready`, `held`, `installing`, `error`. */
  state: string;
  current_version: string;
  /** Unix milliseconds of the last check. */
  last_check_at: number | null;
  version: string | null;
  notes_url: string | null;
  progress: number | null;
  /** The running version is blocked by the signed manifest: "This version has a known problem". */
  blocked: boolean;
  error_kind: string | null;
  /** What holds "Install now" back: `answer`, `import`, `download`, `backup`. */
  waits_for: string | null;
  previous_version: string | null;
};

/** Group SH (`msd_diag::selftest::StartCheck`): one start check; `kind` is set when it failed. */
export type StartCheck = {
  id: string;
  ok: boolean;
  kind?: string | null;
  detail?: string | null;
  late?: boolean;
  ms: number;
};

/** Group SH: `app_self_test` (plan 7.7). */
export type StartReport = {
  ok: boolean;
  checks: StartCheck[];
  webview2_version?: string | null;
  elapsed_ms: number;
};

/** Group SH: the last data-folder move (`repair_move_result`, `app_notices.data_move`). */
export type MoveResult = {
  ok: boolean;
  kind?: string | null;
  from: string;
  to: string;
  files: number;
  bytes: number;
  left_behind?: number;
  at: number;
};

export type IntegrityNotice = {
  /** `corpus_rebuilding`, `catalog_restored`, `catalog_fresh`. */
  kind: string;
  backup_date: string | null;
};

/** Group SH: `app_notices`, read once when the app frame opens. */
export type AppNotices = {
  integrity: IntegrityNotice | null;
  data_move: MoveResult | null;
};

/** Group SH: `repair_remove_models`, `repair_move_data`, `repair_reinstall_previous`. */
export type RepairOutcome = {
  ok: boolean;
  cancelled?: boolean;
  kind?: string | null;
  detail?: string | null;
  bytes?: number | null;
  /** Remove models: the roles removed (`embed`, `chat`, `rerank`), named by the UI. */
  roles?: string[];
};

/** Group RT: `components_network`. */
export type NetworkState = {
  cost: "metered" | "unmetered" | "unknown";
  ask_on_metered: boolean;
  metered_allowed: boolean;
  downloads_wait: boolean;
};
