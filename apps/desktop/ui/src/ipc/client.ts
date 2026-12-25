import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CommandName, EventName, OptionalCommandName } from "./bindings";
import { mockInvoke, mockListen } from "./mock";

export function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function camel(key: string): string {
  return key.replace(/_([a-z0-9])/g, (_, letter: string) => letter.toUpperCase());
}

/**
 * Tauri 2 maps command arguments to camelCase keys unless a command opts out.
 * The UI writes snake_case (the api.rs field names) and sends both spellings,
 * because Tauri ignores keys a command does not take.
 */
export function withArgAliases(args: unknown): Record<string, unknown> | undefined {
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    return undefined;
  }
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(args as Record<string, unknown>)) {
    out[key] = value;
    const alias = camel(key);
    if (alias !== key && !(alias in out)) {
      out[alias] = value;
    }
  }
  return out;
}

/**
 * Reading and changing settings happens in the order the page asked. In the app each call runs
 * on a thread of its own, so of two changes the later one could be saved first.
 */
const IN_ORDER: ReadonlySet<CommandName> = new Set<CommandName>(["settings_get", "settings_set"]);
let lastInOrder: Promise<unknown> = Promise.resolve();

export async function invokeCommand<T>(command: CommandName, args?: unknown): Promise<T> {
  if (!inTauri()) {
    return mockInvoke<T>(command, args);
  }
  const call = () => invoke<T>(command, withArgAliases(args));
  if (!IN_ORDER.has(command)) {
    return call();
  }
  const mine = lastInOrder.then(call);
  lastInOrder = mine.catch(() => undefined);
  return mine;
}

/**
 * Calls a command that a Rust lane may not have registered yet. Returns
 * `undefined` when the command is missing, so callers can fall back.
 */
export async function invokeOptional<T>(
  command: OptionalCommandName,
  args?: unknown,
): Promise<T | undefined> {
  if (!inTauri()) {
    return mockInvoke<T>(command, args);
  }
  try {
    return await invoke<T>(command, withArgAliases(args));
  } catch (error) {
    if (isMissingCommand(error)) {
      return undefined;
    }
    throw error;
  }
}

export function isMissingCommand(error: unknown): boolean {
  const text = errorText(error);
  return /not found|unknown command|not allowed|isn.t allowed/i.test(text);
}

export function errorText(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message;
  }
  if (error && typeof error === "object" && "message" in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") {
      return message;
    }
  }
  return "";
}

/**
 * Opens a link through `open_external` (https only; the core refuses hosts it cannot seek).
 * Resolves to `null` when the link opened, or to the core's reason when it did not, so the
 * screen can offer the link to copy instead.
 */
export async function openExternal(url: string): Promise<string | null> {
  try {
    await invokeCommand("open_external", { url });
    return null;
  } catch (error) {
    return errorText(error) || "not opened";
  }
}

export type Unlisten = () => void;

/** Subscribes to a Tauri event, or to the mock bus in the browser preview. */
export async function listenEvent<T>(name: EventName, handler: (payload: T) => void): Promise<Unlisten> {
  if (!inTauri()) {
    return mockListen<T>(name, handler);
  }
  try {
    return await listen<T>(name, (event) => handler(event.payload));
  } catch {
    return () => undefined;
  }
}

export type FileDropEvent =
  | { type: "enter"; paths: string[] }
  | { type: "over" }
  | { type: "drop"; paths: string[] }
  | { type: "leave" };

/**
 * Window-wide file drop. In Tauri the webview's drag-drop event carries file
 * paths and Rust reads the files. The browser preview has no paths, so it
 * returns a no-op and screens keep their FileInput.
 */
export async function onFileDrop(handler: (event: FileDropEvent) => void): Promise<Unlisten> {
  if (!inTauri()) {
    return () => undefined;
  }
  try {
    const { getCurrentWebview } = await import("@tauri-apps/api/webview");
    return await getCurrentWebview().onDragDropEvent((event) => {
      const payload = event.payload;
      if (payload.type === "drop" || payload.type === "enter") {
        handler({ type: payload.type, paths: payload.paths });
      } else {
        handler({ type: payload.type });
      }
    });
  } catch {
    return () => undefined;
  }
}

export const TRANSCRIPT_EXTENSIONS = ["txt", "md", "srt", "vtt", "json", "docx"] as const;

/**
 * Native file chooser through the dialog plugin (`plugin:dialog|open`).
 * Returns `null` in the browser preview or when the plugin is not available,
 * so the caller can fall back to the FileInput.
 */
export async function pickTranscriptFiles(title: string, filterName: string): Promise<string[] | null> {
  if (!inTauri()) {
    return null;
  }
  try {
    const picked = await invoke<string | string[] | null>("plugin:dialog|open", {
      options: {
        title,
        multiple: true,
        directory: false,
        filters: [{ name: filterName, extensions: [...TRANSCRIPT_EXTENSIONS] }],
      },
    });
    if (picked == null) {
      return [];
    }
    return Array.isArray(picked) ? picked : [picked];
  } catch {
    return null;
  }
}

export function isTranscriptPath(path: string): boolean {
  const lower = path.toLowerCase();
  return TRANSCRIPT_EXTENSIONS.some((ext) => lower.endsWith(`.${ext}`));
}

export function fileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}
