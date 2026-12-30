import type { MemoryPackCredits } from "../../src/billing/memory-credit-ledger.js";

/** One pack balance, whoever asks, for a ledger tested without an account store. */
export function packOf(credits: number): MemoryPackCredits & { packCredits(): number } {
  let left = credits;
  return {
    packCredits: () => left,
    takePackCredits: (_userId, taken) => void (left -= taken),
  };
}
