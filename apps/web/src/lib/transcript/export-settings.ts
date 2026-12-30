import type { ExportFormat } from "../api/types";
import { EXPORT_FORMATS } from "../api/types";

export type ExportLayout = "lines" | "paragraphs";

/** How a transcript is copied and downloaded. The defaults give the same files as before the settings existed. */
export interface ExportSettings {
  readonly format: ExportFormat;
  readonly timestamps: boolean;
  readonly layout: ExportLayout;
  /** Null until the person chooses: each format then keeps its own default (see `detailsFor`). */
  readonly details: boolean | null;
  readonly speakers: boolean;
}

export const DEFAULT_EXPORT_SETTINGS: ExportSettings = {
  format: "txt",
  timestamps: true,
  layout: "lines",
  details: null,
  speakers: true,
};

const STORAGE_KEY = "ms_export_settings";

/** Whether timestamps, layout and details can be chosen for this format. */
export function hasTextSettings(format: ExportFormat): boolean {
  switch (format) {
    case "txt":
    case "md":
    case "docx":
      return true;
    case "srt":
    case "vtt":
    case "json":
      return false;
    default: {
      const unreachable: never = format;
      throw new Error(`Unhandled export format: ${String(unreachable)}`);
    }
  }
}

export function hasSpeakerSetting(format: ExportFormat): boolean {
  return format !== "json";
}

/** Title and details: the person's choice for every format, or on for Markdown and DOCX only. */
export function detailsFor(settings: ExportSettings, format: ExportFormat): boolean {
  return settings.details ?? (format === "md" || format === "docx");
}

/**
 * Query parameters for GET /export. A setting that matches what the API does by itself is left out, so the
 * default TXT, Markdown, SRT, VTT and JSON addresses are unchanged. DOCX always says `details`, because
 * without it the API writes the title and leaves out the details.
 */
export function exportParams(settings: ExportSettings): ReadonlyArray<readonly [string, string]> {
  const { format } = settings;
  const params: [string, string][] = [];
  if (hasTextSettings(format)) {
    if (!settings.timestamps) params.push(["timestamps", "off"]);
    if (settings.layout === "paragraphs") params.push(["layout", "paragraphs"]);
    const details = detailsFor(settings, format);
    if (format === "docx" || details !== (format === "md")) params.push(["details", details ? "on" : "off"]);
  }
  if (hasSpeakerSetting(format) && !settings.speakers) params.push(["speakers", "off"]);
  return params;
}

/** Reads the remembered choice. Each field is checked on its own; anything unusable takes its default. */
export function parseExportSettings(raw: string | null): ExportSettings {
  if (raw === null) return DEFAULT_EXPORT_SETTINGS;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return DEFAULT_EXPORT_SETTINGS;
  }
  if (typeof value !== "object" || value === null) return DEFAULT_EXPORT_SETTINGS;
  const stored = value as Readonly<Record<string, unknown>>;
  const bool = (key: string): boolean | null => (typeof stored[key] === "boolean" ? stored[key] : null);
  return {
    format: EXPORT_FORMATS.find((format) => format === stored["format"]) ?? DEFAULT_EXPORT_SETTINGS.format,
    timestamps: bool("timestamps") ?? DEFAULT_EXPORT_SETTINGS.timestamps,
    layout: stored["layout"] === "paragraphs" ? "paragraphs" : "lines",
    details: bool("details"),
    speakers: bool("speakers") ?? DEFAULT_EXPORT_SETTINGS.speakers,
  };
}

export function readExportSettings(): ExportSettings {
  try {
    return parseExportSettings(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return DEFAULT_EXPORT_SETTINGS;
  }
}

export function writeExportSettings(settings: ExportSettings): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Private browsing can block storage. The choice still applies on this page.
  }
}
