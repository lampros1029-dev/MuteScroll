import type { ClientLabel } from "../jobs/client.js";
import { utcDay, type FailedCallCount, type JobOutcomeStore } from "../jobs/job-outcomes.js";
import { logEvent } from "../log.js";

const WRITE_AFTER_MS = 5_000;

/**
 * Adds up failed MCP calls in memory and writes each total once, a few seconds later. Anybody can send bad
 * calls, and a write for each of them would all wait for the same database row. It holds few rows, because
 * reasons and labels are closed lists. A crash loses the last seconds.
 */
export class FailedCallCounter {
  private pending = new Map<string, FailedCallCount>();
  private timer: NodeJS.Timeout | undefined;
  private writing: Promise<void> = Promise.resolve();

  constructor(
    private readonly store: JobOutcomeStore,
    private readonly now: () => number,
  ) {}

  /** `reason` is one of our own codes, never text from the call. */
  count(reason: string, client: ClientLabel): void {
    this.add({ day: utcDay(this.now()), reason, client, count: 1 });
    this.timer ??= setTimeout(() => void this.flush(), WRITE_AFTER_MS).unref();
  }

  /** Writes what is waiting. Resolves when it is stored, or kept for the next write because the store failed. */
  flush(): Promise<void> {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.writing = this.writing.then(() => this.write());
    return this.writing;
  }

  private async write(): Promise<void> {
    const rows = [...this.pending.values()];
    this.pending = new Map();
    let failed = false;
    for (const row of rows) {
      // After one failure the rest waits too, so an unreachable database is asked once and not once per row.
      if (!failed) failed = await this.store.addFailedCalls(row).then(() => false, () => true);
      if (failed) this.add(row);
    }
    if (failed) logEvent("mcp.failed_calls_not_written");
  }

  private add(row: FailedCallCount): void {
    const id = `${row.day}|${row.reason}|${row.client}`;
    this.pending.set(id, { ...row, count: row.count + (this.pending.get(id)?.count ?? 0) });
  }
}
