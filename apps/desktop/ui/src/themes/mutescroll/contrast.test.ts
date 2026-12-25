import { describe, expect, it } from "vitest";
import { contrastRatio } from "./contrast";

describe("mutescroll theme contrast", () => {
  it("keeps accent text pairs above 4.5:1", () => {
    expect(contrastRatio("#fffaf4", "#b3361b")).toBeGreaterThan(5.7);
    expect(contrastRatio("#1d1b16", "#ff8a5c")).toBeGreaterThan(7.3);
    expect(contrastRatio("#b3361b", "#f6f2ea")).toBeGreaterThan(5.3);
  });

  it("keeps the warm status colours readable in both modes", () => {
    const light = { body: "#f6f2ea", card: "#fbf9f4" };
    const dark = { body: "#14130f", card: "#1c1a15" };
    const pairs: Array<[string, string, number]> = [
      // Banner text on its muted fill.
      ["#253747", "#e2e4df", 7],
      ["#2e4117", "#e4e8d2", 7],
      ["#4a3305", "#f3e2bf", 7],
      ["#c3d5e4", "#1f2730", 7],
      ["#c9dba9", "#222a19", 7],
      ["#efd29c", "#33281a", 7],
      // Status text on the page and on cards.
      ["#33506a", light.body, 4.5],
      ["#40592a", light.body, 4.5],
      ["#7a5208", light.body, 4.5],
      ["#33506a", light.card, 4.5],
      ["#b3cbdc", dark.body, 4.5],
      ["#b5cf8f", dark.body, 4.5],
      ["#ebc27a", dark.body, 4.5],
      ["#b3cbdc", dark.card, 4.5],
    ];
    for (const [fg, bg, min] of pairs) {
      expect(contrastRatio(fg, bg), `${fg} on ${bg}`).toBeGreaterThan(min);
    }
  });

  it("does not use the hover orange as text on light paper", () => {
    expect(contrastRatio("#ff8a5c", "#f6f2ea")).toBeLessThan(3);
  });
});
