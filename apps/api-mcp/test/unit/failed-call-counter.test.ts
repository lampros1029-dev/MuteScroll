import { afterEach, describe, expect, it, vi } from "vitest";

import { MemoryJobOutcomeStore, type FailedCallCount } from "../../src/jobs/job-outcomes.js";
import { FailedCallCounter } from "../../src/mcp/failed-call-counter.js";

const DEC_22 = Date.UTC(2026, 11, 22, 12);

describe("FailedCallCounter", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  function open(): { store: MemoryJobOutcomeStore; writes: FailedCallCount[]; counter: FailedCallCounter; clock: { now: number } } {
    const store = new MemoryJobOutcomeStore();
    const writes: FailedCallCount[] = [];
    const add = store.addFailedCalls.bind(store);
    store.addFailedCalls = async (row) => {
      writes.push(row);
      await add(row);
    };
    const clock = { now: DEC_22 };
    return { store, writes, counter: new FailedCallCounter(store, () => clock.now), clock };
  }

  it("writes many equal failures as one row, a few seconds later", async () => {
    vi.useFakeTimers();
    const { store, writes, counter } = open();
    for (let i = 0; i < 1000; i += 1) counter.count("unknown_tool", "other");
    counter.count("invalid_url", "chatgpt");
    expect(writes).toEqual([]);

    await vi.advanceTimersByTimeAsync(10_000);
    expect(writes).toEqual([
      { day: "2026-12-22", reason: "unknown_tool", client: "other", count: 1000 },
      { day: "2026-12-22", reason: "invalid_url", client: "chatgpt", count: 1 },
    ]);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(writes).toHaveLength(2);

    counter.count("invalid_url", "chatgpt");
    await vi.advanceTimersByTimeAsync(10_000);
    expect(await store.listFailedCallsSince("2026-12-22")).toMatchObject([{ reason: "invalid_url", count: 2 }, { reason: "unknown_tool", count: 1000 }]);
  });

  it("counts under the day of the call, not of the write", async () => {
    const { store, counter, clock } = open();
    counter.count("invalid_url", "chatgpt");
    clock.now += 24 * 60 * 60 * 1000;
    await counter.flush();
    expect(await store.listFailedCallsSince("2026-12-01")).toEqual([{ day: "2026-12-22", reason: "invalid_url", client: "chatgpt", count: 1 }]);
  });

  it("keeps the numbers while the database is away, and never writes one twice", async () => {
    const { store, counter } = open();
    const add = store.addFailedCalls;
    store.addFailedCalls = () => Promise.reject(new Error("database down"));
    counter.count("invalid_url", "chatgpt");
    counter.count("not_found", "claude");
    await counter.flush();
    counter.count("invalid_url", "chatgpt");

    store.addFailedCalls = add;
    await Promise.all([counter.flush(), counter.flush()]);
    await counter.flush();
    expect(await store.listFailedCallsSince("2026-12-01")).toMatchObject([{ reason: "invalid_url", count: 2 }, { reason: "not_found", count: 1 }]);
  });
});
