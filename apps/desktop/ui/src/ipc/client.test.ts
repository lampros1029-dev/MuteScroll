import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<{ command: string; finish: (error?: Error) => void }> = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string) =>
    new Promise<string>((resolve, reject) => {
      calls.push({ command, finish: (error) => (error ? reject(error) : resolve(command)) });
    }),
}));

import { invokeCommand } from "./client";

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("commands sent to the app", () => {
  beforeEach(() => {
    calls.length = 0;
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("sends settings one after another, also after one fails, and never holds up a search", async () => {
    const first = invokeCommand("settings_set", { theme: "dark" });
    const second = invokeCommand("settings_set", { theme: "light" });
    const read = invokeCommand("settings_get");
    const search = invokeCommand("search_query", { query: "pricing" });
    await settle();
    expect(calls.map((call) => call.command)).toEqual(["search_query", "settings_set"]);
    calls[0].finish();
    await expect(search).resolves.toBe("search_query");

    calls[1].finish(new Error("the disk is full"));
    await expect(first).rejects.toThrow("the disk is full");
    await settle();
    expect(calls).toHaveLength(3);
    calls[2].finish();
    await expect(second).resolves.toBe("settings_set");
    await settle();
    expect(calls[3].command).toBe("settings_get");
    calls[3].finish();
    await expect(read).resolves.toBe("settings_get");
  });
});
