import { describe, expect, it } from "vitest";
import { CORE_KINDS, type KindGroup } from "../ipc/core-kinds";
import { copyEl } from "./el";
import { copy } from "./en";
import { catalogs } from "./index";
import { kindKey, kindText } from "./kinds";

const GREEK = /[\u0370-\u03ff]/;

describe("core kinds twin test", () => {
  it("has English and Greek text for every kind the Rust core can emit", () => {
    const missing: string[] = [];
    for (const [group, kinds] of Object.entries(CORE_KINDS) as Array<[KindGroup, readonly string[]]>) {
      expect(kinds.length, group).toBeGreaterThan(0);
      for (const kind of kinds) {
        const key = kindKey(group, kind);
        const en = (copy as Record<string, string>)[key];
        const el = (copyEl as Record<string, string>)[key];
        if (!en || !el) {
          missing.push(key);
          continue;
        }
        expect(en.trim(), key).not.toBe("");
        expect(el, `${key} has Greek text`).toMatch(GREEK);
      }
    }
    expect(missing).toEqual([]);
  });

  it("has no stale kind keys the core no longer sends", () => {
    const known = new Set(
      (Object.entries(CORE_KINDS) as Array<[KindGroup, readonly string[]]>).flatMap(([group, kinds]) =>
        kinds.map((kind) => kindKey(group, kind)),
      ),
    );
    const stale = Object.keys(copy).filter((key) => key.startsWith("k_") && !known.has(key));
    expect(stale).toEqual([]);
  });

  it("fills placeholders and falls back to null for unknown kinds", () => {
    expect(kindText(catalogs.en, "start", "webview2_old", { version: "110.0" })).toContain("110.0");
    expect(kindText(catalogs.el, "integrity", "catalog_restored", { date: "2026-12-20" })).toContain("2026-12-20");
    expect(kindText(catalogs.en, "runtime", "not_a_kind")).toBeNull();
    expect(kindText(catalogs.en, "runtime", null)).toBeNull();
    expect(CORE_KINDS.runtime).toContain("missing_vc_runtime");
    expect(CORE_KINDS.component).toContain("metered");
  });
});
