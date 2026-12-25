import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
// Not in the package's exports map: imported by path so the test sees the exact rules Astryx injects.
import {
  SLIDE_RULES_ID,
  slideRulesCss,
} from "../../../node_modules/@astryxdesign/core/dist/Layer/layerSlideRules.js";

const cssPath = fileURLToPath(new URL("./astryx-layer-slide-rules.css", import.meta.url));
const htmlPath = fileURLToPath(new URL("../../../index.html", import.meta.url));
const mainPath = fileURLToPath(new URL("../../main.tsx", import.meta.url));

/** The file without its leading comment. */
function rulesIn(text: string): string {
  return text.replace(/^\/\*[\s\S]*?\*\/\s*/, "").trim();
}

describe("Astryx layer slide rules under the app CSP", () => {
  it("ships the same @position-try rules that Astryx would inject", () => {
    const expected = slideRulesCss();
    const file = readFileSync(cssPath, "utf8");
    if (process.env.MSD_UPDATE_SLIDE_RULES === "1" && rulesIn(file) !== expected) {
      const header = file.match(/^\/\*[\s\S]*?\*\/\s*/)?.[0] ?? "";
      writeFileSync(cssPath, `${header}${expected}\n`);
      return;
    }
    expect(rulesIn(file)).toBe(expected);
    expect(expected).toContain("@position-try --astryx-layer-slide-above-same");
  });

  it("marks the document so Astryx skips its inline <style>", () => {
    const html = readFileSync(htmlPath, "utf8");
    expect(SLIDE_RULES_ID).toBe("astryx-layer-slide-rules");
    expect(html).toMatch(new RegExp(`<meta[^>]*\\bid="${SLIDE_RULES_ID}"`));
    expect(readFileSync(mainPath, "utf8")).toContain("./themes/mutescroll/astryx-layer-slide-rules.css");
  });
});
