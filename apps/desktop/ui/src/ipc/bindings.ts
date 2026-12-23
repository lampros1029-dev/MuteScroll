/**
 * Phase 1 IPC contract. tauri-specta will overwrite this file at the freeze.
 * Command names match `src-tauri/src/main.rs`.
 */

export type NotImplemented = { command: string };

export type Library = {
  id: string;
  name: string;
  shared: boolean;
};

export type Transcript = {
  id: string;
  title: string;
  language: string | null;
};

export type Segment = {
  idx: number;
  start_ms: number | null;
  end_ms: number | null;
  speaker: string | null;
  text: string;
};

export type SearchQuery = {
  query: string;
  library: string | null;
};

export type SearchHit = {
  id: string;
  transcript_id: string;
  timestamp: string;
  text: string;
};

export type SearchResponse = {
  results: SearchHit[];
  confidence: string;
  search_mode: string;
};

export type Citation = {
  transcript_id: string;
  timestamp: string;
  text: string;
};

export type AnswerEvent = {
  kind: string;
  text: string | null;
};

export type ComponentState = {
  id: string;
  status: string;
  progress?: number | null;
  received?: number;
  total?: number;
};

export type ChatbotProfile = {
  id: string;
  name: string;
  description: string;
  voice: "neutral" | "coach" | "teacher" | "researcher";
  instructions: string;
  language: "auto" | "en" | "el";
  length: "short" | "normal" | "detailed";
  strictness: "strict" | "balanced";
  starters: string[];
};

export type ClientState = {
  id: string;
  connected: boolean;
};

export type DetectedClient = {
  id: string;
  found: boolean;
};

export type DiagReport = {
  ok: boolean;
  notes: string[];
};

export type Settings = {
  theme: "system" | "light" | "dark";
  model: "starter" | "larger";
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
