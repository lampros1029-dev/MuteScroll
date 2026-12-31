/**
 * Text for every `kind` the Rust core sends (start checks, updates, Repair, runtime and
 * component problems, integrity notices, import and library errors). The keys live in the copy
 * catalogs as `k_<group>_<kind>`; `kinds.test.ts` checks that every kind the core can emit
 * (`ipc/core-kinds.ts`, written by a Rust test) has text in each language.
 */
import { fill, type Copy, type CopyKey } from "./index";
import type { KindGroup } from "../ipc/core-kinds";

export function kindKey(group: KindGroup, kind: string): string {
  return `k_${group}_${kind}`;
}

/** The sentence for `kind`, filled with `values`, or null when the UI has none. */
export function kindText(
  copy: Copy,
  group: KindGroup,
  kind: string | null | undefined,
  values: Record<string, string | number> = {},
): string | null {
  if (!kind) {
    return null;
  }
  const key = kindKey(group, kind) as CopyKey;
  const text = (copy as Record<string, string | undefined>)[key];
  return typeof text === "string" ? fill(text, values) : null;
}
