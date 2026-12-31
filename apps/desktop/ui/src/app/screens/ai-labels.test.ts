import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { catalogs } from "../../copy";
import { copy as en } from "../../copy/en";
import { copyEl as el } from "../../copy/el";
import { LANGUAGES } from "../../languages";
import { aiLabel, answerForCopy, type Turn } from "./Ask";

const coreTexts = join(dirname(fileURLToPath(import.meta.url)), "../../../../crates/msd-types/src/texts");

const turn = (extra: Partial<Turn>): Turn => ({ answer: "Text.", citations: [], label: null, summary: false, ...extra }) as Turn;

describe("AI labels", () => {
  it("say AI even when the model name is missing", () => {
    expect(aiLabel(turn({}), en)).toBe("AI answer from the model on this PC");
    expect(aiLabel(turn({ summary: true }), en)).toBe("AI summary from the model on this PC");
    expect(aiLabel(turn({}), el)).toMatch(/^Απάντηση ΤΝ /);
    expect(aiLabel(turn({ summary: true }), el)).toMatch(/^Περίληψη ΤΝ /);
    expect(aiLabel(turn({ label: "AI answer from Qwen3.5-2B on this PC" }), en)).toBe("AI answer from Qwen3.5-2B on this PC");
  });

  it("go along with a copied summary", () => {
    expect(answerForCopy(turn({ summary: true }), () => "", en)).toContain(en.askSummary);
  });

  it.each(LANGUAGES)("show the first-run notice and know the refusal the core writes in $englishName", ({ code }) => {
    const core = readFileSync(join(coreTexts, `${code}.rs`), "utf8");
    expect(core).toContain(`first_run_notice: ${JSON.stringify(catalogs[code].askAiNotice)}`);
    expect(core).toContain(`refusal: ${JSON.stringify(catalogs[code].askRefusal)}`);
  });
});
