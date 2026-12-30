import {
  chargeKey,
  creditsLeft,
  packKey,
  PACK_PERIOD,
  releaseKey,
  reserveKey,
  splitCharge,
  type CreditBalance,
  type CreditLedger,
  type ReserveInput,
  type SettleInput,
} from "./credit-ledger.js";

type EntryKind = "reserve" | "release" | "charge";

interface Entry {
  readonly key: string;
  readonly runKey: string;
  readonly userId: string;
  readonly jobId: string;
  readonly period: string;
  readonly kind: EntryKind;
  readonly credits: number;
  readonly createdAt: number;
}

/** Pack balances. Synchronous, so the ledger can read and spend them in one step with its own rows. */
export interface MemoryPackCredits {
  packCredits(userId: string): number;
  takePackCredits(userId: string, credits: number): void;
}

const NO_PACKS: MemoryPackCredits = { packCredits: () => 0, takePackCredits: () => undefined };

/** Single-process ledger with the same rules as the Postgres one. Methods do no I/O, so each check and write is atomic. */
export class MemoryCreditLedger implements CreditLedger {
  private readonly entries: Entry[] = [];
  private readonly keys = new Set<string>();

  constructor(private readonly packs: MemoryPackCredits = NO_PACKS) {}

  async reserve(input: ReserveInput): Promise<{ readonly ok: boolean }> {
    if (this.keys.has(reserveKey(input.runKey))) return { ok: true };
    if (input.credits > creditsLeft(input.allowance, this.parts(input.userId, input.period))) return { ok: false };
    this.append({
      key: reserveKey(input.runKey),
      runKey: input.runKey,
      userId: input.userId,
      jobId: input.jobId,
      period: input.period,
      kind: "reserve",
      credits: input.credits,
      createdAt: input.now,
    });
    return { ok: true };
  }

  async settle(input: SettleInput): Promise<number> {
    const run = { runKey: input.runKey, userId: input.userId, jobId: input.jobId, period: input.period, createdAt: input.now };
    this.appendOnce({ ...run, key: releaseKey(input.runKey), kind: "release", credits: input.reserved });
    const settled = this.entries.filter((entry) => entry.kind === "charge" && entry.runKey === input.runKey);
    if (settled.length > 0) return settled.reduce((total, entry) => total + entry.credits, 0);
    const { plan, pack } =
      input.allowance === undefined
        ? { plan: input.charged, pack: 0 }
        : splitCharge(input.charged, input.allowance, this.parts(input.userId, input.period));
    if (plan > 0) this.append({ ...run, key: chargeKey(input.runKey), kind: "charge", credits: plan });
    if (pack > 0) {
      this.append({ ...run, key: packKey(input.runKey), period: PACK_PERIOD, kind: "charge", credits: pack });
      this.packs.takePackCredits(input.userId, pack);
    }
    return plan + pack;
  }

  async releaseStaleHolds(cutoff: number, now: number): Promise<number> {
    const stale = this.entries.filter((entry) => entry.kind === "reserve" && entry.createdAt <= cutoff);
    let released = 0;
    for (const hold of stale) {
      if (this.keys.has(releaseKey(hold.runKey))) continue;
      this.append({ ...hold, key: releaseKey(hold.runKey), kind: "release", createdAt: now });
      released += 1;
    }
    return released;
  }

  async used(userId: string, period: string): Promise<number> {
    const { charged, held } = this.parts(userId, period);
    return charged + held;
  }

  async balance(userId: string, period: string): Promise<CreditBalance> {
    return this.parts(userId, period);
  }

  /** When each account was first charged for a finished transcript. */
  firstChargeTimes(): ReadonlyMap<string, number> {
    const first = new Map<string, number>();
    for (const entry of this.entries) {
      if (entry.kind !== "charge") continue;
      first.set(entry.userId, Math.min(first.get(entry.userId) ?? entry.createdAt, entry.createdAt));
    }
    return first;
  }

  private parts(userId: string, period: string): CreditBalance {
    let charged = 0;
    let held = 0;
    for (const entry of this.entries) {
      if (entry.userId !== userId || entry.period !== period) continue;
      if (entry.kind === "charge") charged += entry.credits;
      else held += entry.kind === "release" ? -entry.credits : entry.credits;
    }
    return { charged, held, pack: Math.max(0, this.packs.packCredits(userId)) };
  }

  private append(entry: Entry): void {
    this.entries.push(entry);
    this.keys.add(entry.key);
  }

  private appendOnce(entry: Entry): void {
    if (!this.keys.has(entry.key)) this.append(entry);
  }
}
