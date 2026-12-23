import { describe, expect, it } from "vitest";
import { contrastRatio } from "./contrast";

describe("mutescroll theme contrast", () => {
  it("keeps accent text pairs above 4.5:1", () => {
    expect(contrastRatio("#fffaf4", "#b3361b")).toBeGreaterThan(5.7);
    expect(contrastRatio("#1d1b16", "#ff8a5c")).toBeGreaterThan(7.3);
    expect(contrastRatio("#b3361b", "#f6f2ea")).toBeGreaterThan(5.3);
  });

  it("does not use the hover orange as text on light paper", () => {
    expect(contrastRatio("#ff8a5c", "#f6f2ea")).toBeLessThan(3);
  });
});
