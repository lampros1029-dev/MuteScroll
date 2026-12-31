import { describe, expect, it } from "vitest";
import { CORE_KINDS, type KindGroup } from "../ipc/core-kinds";
import { LANGUAGES } from "../languages";
import { copyEl } from "./el";
import { copy } from "./en";
import { catalogs } from "./index";
import { kindKey, kindText } from "./kinds";

const GREEK = /[\u0370-\u03ff]/;

describe("core kinds twin test", () => {
  it.each(LANGUAGES)("has text in $englishName for every kind the Rust core can emit", ({ code }) => {
    const catalog = catalogs[code] as Record<string, string>;
    const missing: string[] = [];
    for (const [group, kinds] of Object.entries(CORE_KINDS) as Array<[KindGroup, readonly string[]]>) {
      expect(kinds.length, group).toBeGreaterThan(0);
      missing.push(...kinds.map((kind) => kindKey(group, kind)).filter((key) => !catalog[key]?.trim()));
    }
    expect(missing).toEqual([]);
  });

  it("writes the Greek ones in Greek", () => {
    const kinds = Object.entries(copyEl).filter(([key]) => key.startsWith("k_"));
    expect(kinds.filter(([, text]) => !GREEK.test(text))).toEqual([]);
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
