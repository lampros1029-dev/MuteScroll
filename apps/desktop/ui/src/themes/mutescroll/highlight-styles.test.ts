import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const cssPath = fileURLToPath(new URL("./astryx-highlight.css", import.meta.url));
const mainPath = fileURLToPath(new URL("../../main.tsx", import.meta.url));

/** The file without its leading comment. */
function rulesIn(text: string): string {
  return text.replace(/^\/\*[\s\S]*?\*\/\s*/, "").trim();
}

/** The exact text Astryx's CodeBlock would inject as an inline <style> (blocked by the app CSP). */
async function injectedText(): Promise<string> {
  let captured = "";
  const previous = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = {
    createElement: () => ({ setAttribute() {}, textContent: "" }),
    head: {
      appendChild(element: { textContent: string }) {
        captured = element.textContent;
      },
    },
  };
  try {
    // Not in the package's exports map: imported by path so the test sees what Astryx injects.
    const module = await import("../../../node_modules/@astryxdesign/core/dist/CodeBlock/highlightStyles.js");
    module.ensureHighlightStyles();
  } finally {
    (globalThis as { document?: unknown }).document = previous;
  }
  return captured.trim();
}

describe("Astryx CodeBlock highlight rules under the app CSP", () => {
  it("ships the same rules that Astryx would inject", async () => {
    const expected = await injectedText();
    expect(expected).toContain("::highlight(astryx-keyword)");
    const file = readFileSync(cssPath, "utf8");
    if (process.env.MSD_UPDATE_SLIDE_RULES === "1" && rulesIn(file) !== expected) {
      const header = file.match(/^\/\*[\s\S]*?\*\/\s*/)?.[0] ?? "";
      writeFileSync(cssPath, `${header}${expected}\n`);
      return;
    }
    expect(rulesIn(file)).toBe(expected);
  });

  it("is loaded with the app's own stylesheets", () => {
    expect(readFileSync(mainPath, "utf8")).toContain("./themes/mutescroll/astryx-highlight.css");
  });
});
