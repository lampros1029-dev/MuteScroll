/**
 * Contract test against the real Rust sources. It reads `src-tauri/src/main.rs` and
 * `src-tauri/src/commands/*.rs` at test time, so it follows the Rust lanes as they
 * change command bodies, and checks the feature screens' calls:
 * - every command the UI calls through `invokeCommand` is registered in `generate_handler!`,
 *   and every optional command is either registered or called through `invokeOptional`;
 * - every argument the UI sends is a parameter of that Rust command;
 * - every required (non-`Option`) Rust parameter is sent by every call site.
 */
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

/** Reading the Rust sources can be slow while other builds run; give those tests room. */
const FS_TIMEOUT = 120_000;
import { COMMANDS, OPTIONAL_COMMANDS } from "./bindings";

const here = dirname(fileURLToPath(import.meta.url));
const tauriSrc = join(here, "../../../src-tauri/src");
const uiApp = join(here, "../app");

/** Files whose calls this lane owns (feature screens, the library provider and the palette). */
const FEATURE_FILES = [
  "library.tsx",
  "CommandPaletteHost.tsx",
  "screens/AddTranscripts.tsx",
  "screens/Ask.tsx",
  "screens/Chatbot.tsx",
  "screens/Connect.tsx",
  "screens/Help.tsx",
  "screens/Libraries.tsx",
  "screens/Reader.tsx",
  "screens/Search.tsx",
];

/** Parameters Tauri fills itself; the UI never sends them. */
const INJECTED = /^(app|window|webview|state|_?app_handle|handle)$/;
const INJECTED_TYPES = /AppHandle|Window|Webview|State</;

type RustParam = { name: string; optional: boolean };
type RustCommand = { name: string; params: RustParam[] };

function snake(key: string): string {
  return key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
}

function splitParams(list: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let current = "";
  for (const char of list) {
    if (char === "<" || char === "(" || char === "[") depth += 1;
    if (char === ">" || char === ")" || char === "]") depth -= 1;
    if (char === "," && depth === 0) {
      out.push(current);
      current = "";
    } else {
      current += char;
    }
  }
  if (current.trim()) out.push(current);
  return out.map((item) => item.trim()).filter(Boolean);
}

export function parseRustCommands(source: string): RustCommand[] {
  const commands: RustCommand[] = [];
  const pattern = /#\[tauri::command[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*pub\s+(?:async\s+)?fn\s+(\w+)\s*\(([\s\S]*?)\)\s*(?:->|\{)/g;
  for (const match of source.matchAll(pattern)) {
    const params = splitParams(match[2])
      .map((param) => {
        const colon = param.indexOf(":");
        const name = param.slice(0, colon).replace(/^mut\s+/, "").trim();
        const type = param.slice(colon + 1).trim();
        return { name, type };
      })
      .filter(({ name, type }) => name && !INJECTED.test(name) && !INJECTED_TYPES.test(type))
      .map(({ name, type }) => ({ name, optional: /^Option</.test(type) }));
    commands.push({ name: match[1], params });
  }
  return commands;
}

/**
 * Fields `adapters.ts` reads from each Rust result or event payload (serde keeps Rust field
 * names: no struct here uses `rename`). A Rust lane renaming one of them breaks a screen
 * silently, because the adapters fall back to empty values; this list makes it fail here.
 */
const READ_FIELDS: Record<string, string[]> = {
  Library: ["id", "name", "shared", "is_default", "transcript_count"],
  Transcript: ["id", "title", "language", "creator", "duration_s", "source_url", "job_id", "method", "status", "chunk_count", "added_at", "libraries", "injection_flag"],
  Segment: ["idx", "start_ms", "end_ms", "speaker", "text", "uncertain_words"],
  SearchHit: ["id", "transcript_id", "timestamp", "text", "title", "start_ms", "end_ms", "link", "link_kind", "speakers", "language", "score", "bm25_rank", "dense_rank", "rerank_score"],
  SearchResponse: ["results", "confidence", "search_mode", "note"],
  ImportItem: ["file", "verdict", "transcript", "reason", "chunks"],
  ImportProgress: ["done", "total", "file", "verdict"],
  DownloadsScan: ["files"],
  AnswerSource: ["n", "transcript_id", "title", "start_ms", "end_ms", "timestamp", "text", "quote", "source_url", "open_url"],
  AnswerBadge: ["kind", "detail", "value"],
  ChatSources: ["request_id", "sources", "confidence"],
  ChatStatus: ["request_id", "kind", "text", "done", "total"],
  ChatDelta: ["request_id", "text"],
  ChatDone: ["request_id", "kind", "status", "text", "conversation_id", "closest", "candidates", "label", "confidence", "low_confidence", "badges", "error", "answer", "citations", "refused", "stopped", "summary", "flags"],
  ChatTurn: ["id", "conversation_id", "question", "answer", "chatbot", "citations", "label", "created_at"],
  ChatMessageView: ["role", "text", "citations", "label", "status", "kind", "confidence", "badges"],
  ChatModelStatus: ["ready"],
  Chatbot: ["id", "name", "description", "voice", "instructions", "language", "length", "strictness", "starters", "libraries", "is_default", "warning"],
  DetectedClient: ["id", "found", "connected"],
  ConnectPreview: ["summary", "snippet", "path", "method", "url", "command", "before", "after", "libraries"],
  ConnectOutcome: ["ok", "message", "snippet", "needs_restart", "needs_confirm", "path", "opened"],
  SelfTestOutcome: ["ok", "notes"],
  AssistantsState: ["allowed", "pending", "clients"],
  ConnectionRow: ["client", "tool", "at", "allowed", "query_len"],
  PackOutcome: ["cancelled", "folder", "files"],
  BackupOutcome: ["cancelled", "path"],
  RestoreOutcome: ["cancelled"],
  DiagReport: ["ok", "notes"],
};

/** `pub struct Name { pub field: Type, … }` → field names, per struct. */
export function parseRustStructs(source: string): Map<string, string[]> {
  const out = new Map<string, string[]>();
  for (const match of source.matchAll(/pub struct (\w+)\s*\{([\s\S]*?)\n\}/g)) {
    const fields = [...match[2].matchAll(/^\s*pub (\w+)\s*:/gm)].map((field) => field[1]);
    out.set(match[1], fields);
  }
  return out;
}

function rustCommands(): Map<string, RustCommand> {
  const dir = join(tauriSrc, "commands");
  const map = new Map<string, RustCommand>();
  for (const file of readdirSync(dir).filter((name) => name.endsWith(".rs"))) {
    for (const command of parseRustCommands(readFileSync(join(dir, file), "utf8"))) {
      map.set(command.name, command);
    }
  }
  return map;
}

function registered(): Set<string> {
  const main = readFileSync(join(tauriSrc, "main.rs"), "utf8");
  const block = /generate_handler!\[([\s\S]*?)\]/.exec(main)?.[1] ?? "";
  return new Set([...block.matchAll(/commands::\w+::(\w+)/g)].map((match) => match[1]));
}

type CallSite = { file: string; command: string; optional: boolean; keys: string[] | null };

/** Finds `invokeCommand("x", { a, b: 1 })` and `invokeOptional("x", …)` calls; `keys` is null for non-literal args. */
export function callSites(file: string, source: string): CallSite[] {
  const sites: CallSite[] = [];
  const pattern = /invoke(Command|Optional)(?:<[^>()]*(?:<[^>()]*>)?[^>()]*>)?\(\s*"(\w+)"\s*(?:,\s*(\{[\s\S]*?\}|\w+))?\s*\)/g;
  for (const match of source.matchAll(pattern)) {
    const body = match[3];
    let keys: string[] | null = [];
    if (body && body.startsWith("{")) {
      const inner = body.slice(1, -1);
      keys = [];
      for (const part of splitParams(inner)) {
        if (part.startsWith("...")) {
          keys = null;
          break;
        }
        const key = /^(\w+)\s*(?::|$)/.exec(part)?.[1];
        if (key) keys.push(key);
      }
    } else if (body) {
      keys = null;
    }
    sites.push({ file, command: match[2], optional: match[1] === "Optional", keys });
  }
  return sites;
}

function featureCalls(): CallSite[] {
  return FEATURE_FILES.flatMap((file) => callSites(file, readFileSync(join(uiApp, file), "utf8")));
}

describe("IPC contract with the Rust commands", () => {
  it("parses Rust command signatures, including injected handles and Option parameters", () => {
    const parsed = parseRustCommands(`
      #[tauri::command(async, rename_all = "snake_case")]
      pub fn pack_export(app: AppHandle, target: Option<String>, transcript_ids: Option<Vec<String>>) -> Result<P, String> { }
      #[tauri::command]
      pub async fn library_add_transcripts(id: String, transcript_ids: Vec<String>, remove: Option<bool>) -> Result<L, String> { }
    `);
    expect(parsed).toEqual([
      { name: "pack_export", params: [{ name: "target", optional: true }, { name: "transcript_ids", optional: true }] },
      {
        name: "library_add_transcripts",
        params: [
          { name: "id", optional: false },
          { name: "transcript_ids", optional: false },
          { name: "remove", optional: true },
        ],
      },
    ]);
  });

  it("finds the UI's call sites and their argument keys", () => {
    const sites = callSites(
      "x.tsx",
      `invokeCommand<unknown>("search_query", { query: next, library: null });
       invokeOptional("import_sample");
       invokeCommand("chatbot_save", { ...nextProfile, profile: nextProfile });`,
    );
    expect(sites).toEqual([
      { file: "x.tsx", command: "search_query", optional: false, keys: ["query", "library"] },
      { file: "x.tsx", command: "import_sample", optional: true, keys: [] },
      { file: "x.tsx", command: "chatbot_save", optional: false, keys: null },
    ]);
  });

  it("registers every command the feature screens call", () => {
    const handlers = registered();
    const frozen = new Set<string>(COMMANDS);
    for (const site of featureCalls()) {
      if (site.optional) {
        expect(OPTIONAL_COMMANDS as readonly string[], `${site.file}: ${site.command}`).toContain(site.command);
        continue;
      }
      expect(frozen.has(site.command), `${site.file}: ${site.command} is in COMMANDS`).toBe(true);
      expect(handlers.has(site.command), `${site.file}: ${site.command} is in generate_handler!`).toBe(true);
    }
  }, FS_TIMEOUT);

  it("sends only arguments the Rust commands take, and every required one", () => {
    const rust = rustCommands();
    const problems: string[] = [];
    for (const site of featureCalls()) {
      const command = rust.get(site.command);
      if (!command) {
        if (!site.optional) problems.push(`${site.file}: no Rust body for ${site.command}`);
        continue;
      }
      if (site.keys === null) {
        continue;
      }
      const names = new Set(command.params.map((param) => param.name));
      for (const key of site.keys) {
        if (!names.has(snake(key))) {
          problems.push(`${site.file}: ${site.command} does not take "${key}" (takes ${[...names].join(", ") || "nothing"})`);
        }
      }
      for (const param of command.params.filter((item) => !item.optional)) {
        if (!site.keys.map(snake).includes(param.name)) {
          problems.push(`${site.file}: ${site.command} needs "${param.name}"`);
        }
      }
    }
    expect(problems).toEqual([]);
  }, FS_TIMEOUT);

  it("reads result fields that the Rust structs still serialize under those names", () => {
    const sources = [
      readFileSync(join(here, "../../../crates/msd-types/src/api.rs"), "utf8"),
      ...readdirSync(join(tauriSrc, "commands"))
        .filter((name) => name.endsWith(".rs"))
        .map((name) => readFileSync(join(tauriSrc, "commands", name), "utf8")),
    ];
    const structs = new Map<string, Set<string>>();
    for (const source of sources) {
      for (const [name, fields] of parseRustStructs(source)) {
        structs.set(name, new Set([...(structs.get(name) ?? []), ...fields]));
      }
    }
    const problems: string[] = [];
    for (const [name, fields] of Object.entries(READ_FIELDS)) {
      const found = structs.get(name);
      if (!found) {
        problems.push(`no Rust struct ${name}`);
        continue;
      }
      for (const field of fields) {
        if (!found.has(field)) {
          problems.push(`${name}.${field} is gone`);
        }
      }
    }
    expect(problems).toEqual([]);
  }, FS_TIMEOUT);

  it("registers every optional command the UI knows, once the Rust lanes ship it", () => {
    const handlers = registered();
    const rust = rustCommands();
    const shipped = OPTIONAL_COMMANDS.filter((name) => rust.has(name));
    for (const name of shipped) {
      expect(handlers.has(name), `${name} has a body but is not in generate_handler!`).toBe(true);
    }
  }, FS_TIMEOUT);
});
