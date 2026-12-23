import { invoke } from "@tauri-apps/api/core";
import type { CommandName } from "./bindings";
import { mockInvoke } from "./mock";

function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function invokeCommand<T>(command: CommandName, args?: unknown): Promise<T> {
  if (!inTauri()) {
    return mockInvoke<T>(command, args);
  }
  return invoke<T>(command, args as Record<string, unknown> | undefined);
}
