/** How a transcript is laid out: one line per segment, or segments joined into paragraphs. */
export type ExportLayout = "lines" | "paragraphs";

/**
 * Title and facts line. `default` is what each format does by itself: nothing in txt, both in Markdown,
 * the title alone in DOCX.
 */
export type ExportDetails = "default" | "on" | "off";

export interface ExportOptions {
  readonly timestamps: boolean;
  readonly layout: ExportLayout;
  readonly details: ExportDetails;
  readonly speakers: boolean;
}

export const DEFAULT_EXPORT_OPTIONS: ExportOptions = { timestamps: true, layout: "lines", details: "default", speakers: true };

const SWITCH = ["on", "off"] as const;
const LAYOUTS = ["lines", "paragraphs"] as const;

export type ParsedExportOptions =
  | { readonly ok: true; readonly options: ExportOptions }
  | { readonly ok: false; readonly parameter: string; readonly allowed: readonly string[] };

/**
 * Reads the option parameters of an export request. A missing one takes its default. An unknown value is
 * reported by parameter name, for every format, so a typo is never silently ignored.
 */
export function parseExportOptions(query: URLSearchParams): ParsedExportOptions {
  const timestamps = choice(query, "timestamps", SWITCH);
  if (timestamps === null) return refused("timestamps", SWITCH);
  const layout = choice(query, "layout", LAYOUTS);
  if (layout === null) return refused("layout", LAYOUTS);
  const details = choice(query, "details", SWITCH);
  if (details === null) return refused("details", SWITCH);
  const speakers = choice(query, "speakers", SWITCH);
  if (speakers === null) return refused("speakers", SWITCH);
  return {
    ok: true,
    options: {
      timestamps: timestamps !== "off",
      layout: layout ?? DEFAULT_EXPORT_OPTIONS.layout,
      details: details ?? DEFAULT_EXPORT_OPTIONS.details,
      speakers: speakers !== "off",
    },
  };
}

/** The value sent, undefined when the parameter is missing, or null when the value is not allowed. */
function choice<T extends string>(query: URLSearchParams, name: string, allowed: readonly T[]): T | undefined | null {
  const raw = query.get(name);
  if (raw === null) return undefined;
  return allowed.find((value) => value === raw) ?? null;
}

function refused(parameter: string, allowed: readonly string[]): ParsedExportOptions {
  return { ok: false, parameter, allowed };
}
