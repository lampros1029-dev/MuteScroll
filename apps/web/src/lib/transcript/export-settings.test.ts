// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

import { exportUrl } from "../api/client";
import { EXPORT_FORMATS, type ExportFormat } from "../api/types";

import {
  DEFAULT_EXPORT_SETTINGS,
  exportParams,
  parseExportSettings,
  readExportSettings,
  writeExportSettings,
  type ExportSettings,
} from "./export-settings";

function queryFor(changes: Partial<ExportSettings>): string {
  const settings = { ...DEFAULT_EXPORT_SETTINGS, ...changes };
  return exportUrl("job-1", settings.format, exportParams(settings)).split("?")[1] ?? "";
}

describe("export request", () => {
  it("asks for the same files as before while nothing is changed", () => {
    for (const format of ["txt", "md", "srt", "vtt", "json"] as const) expect(queryFor({ format })).toBe(`format=${format}`);
    // The API's own DOCX has the title only; the setting reads "Title and details", so it is asked for.
    expect(queryFor({ format: "docx" })).toBe("format=docx&details=on");
  });

  it("sends one parameter per changed setting", () => {
    expect(queryFor({ timestamps: false })).toBe("format=txt&timestamps=off");
    expect(queryFor({ layout: "paragraphs" })).toBe("format=txt&layout=paragraphs");
    expect(queryFor({ details: true })).toBe("format=txt&details=on");
    expect(queryFor({ speakers: false })).toBe("format=txt&speakers=off");
    expect(queryFor({ format: "md", details: false })).toBe("format=md&details=off");
    expect(queryFor({ format: "docx", details: false, timestamps: false })).toBe("format=docx&timestamps=off&details=off");
  });

  it("does not send a setting the format has no use for", () => {
    const changed = { timestamps: false, layout: "paragraphs", details: true, speakers: false } as const;
    expect(queryFor({ ...changed, format: "srt" })).toBe("format=srt&speakers=off");
    expect(queryFor({ ...changed, format: "vtt" })).toBe("format=vtt&speakers=off");
    expect(queryFor({ ...changed, format: "json" })).toBe("format=json");
  });
});

describe("remembered export settings", () => {
  afterEach(() => {
    window.localStorage.clear();
    vi.restoreAllMocks();
  });

  it("round-trips every format", () => {
    for (const format of EXPORT_FORMATS as readonly ExportFormat[]) {
      const settings: ExportSettings = { format, timestamps: false, layout: "paragraphs", details: false, speakers: false };
      writeExportSettings(settings);
      expect(readExportSettings()).toEqual(settings);
    }
  });

  it("falls back to the defaults for damaged or foreign values", () => {
    for (const raw of [null, "", "{", "null", "[]", '"txt"', "7", '{"format":"pdf","layout":3,"details":"on"}']) {
      expect(parseExportSettings(raw)).toEqual(DEFAULT_EXPORT_SETTINGS);
    }
  });

  it("keeps the valid fields when one is damaged", () => {
    expect(parseExportSettings('{"format":"md","timestamps":"no","speakers":false}')).toEqual({
      ...DEFAULT_EXPORT_SETTINGS,
      format: "md",
      speakers: false,
    });
  });

  it("survives a browser that blocks storage", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(readExportSettings()).toEqual(DEFAULT_EXPORT_SETTINGS);
    expect(() => writeExportSettings(DEFAULT_EXPORT_SETTINGS)).not.toThrow();
  });
});
