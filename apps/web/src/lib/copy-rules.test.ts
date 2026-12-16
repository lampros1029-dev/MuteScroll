// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const SRC = fileURLToPath(new URL("..", import.meta.url));

function sources(): ReadonlyArray<{ readonly name: string; readonly text: string }> {
  return readdirSync(SRC, { recursive: true, encoding: "utf8" })
    .filter((name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name))
    // Wrapped JSX text is joined, so a phrase split over two lines is still found.
    .map((name) => ({ name, text: readFileSync(join(SRC, name), "utf8").replace(/\s+/g, " ") }));
}

const SOURCES = sources();

function filesWith(pattern: RegExp): string[] {
  return SOURCES
    .filter(({ text }) => pattern.test(text))
    .map(({ name }) => name);
}

describe("site copy rules", () => {
  // "does not operate any video platform" on the legal pages is a disclaimer, not a promise.
  it("never promises any video or any link", () => {
    expect(filesWith(/\bany (public )?(video|audio|link)\b(?! (host|platform)\b)/i)).toEqual([]);
  });

  it("lists upload formats from one constant only", () => {
    expect(filesWith(/MP4, MOV/).map((name) => name.replaceAll("\\", "/"))).toEqual(["lib/upload.ts"]);
  });
});
