"use client";

import { useEffect, useState, type MouseEvent } from "react";

import { CopyButton } from "../copy-button";
import { exportUrl } from "../../lib/api/client";
import type { ExportFormat, Transcription } from "../../lib/api/types";
import { formatCredits } from "../../lib/format";
import {
  DEFAULT_EXPORT_SETTINGS,
  detailsFor,
  exportParams,
  hasSpeakerSetting,
  hasTextSettings,
  readExportSettings,
  writeExportSettings,
  type ExportSettings,
} from "../../lib/transcript/export-settings";
import { buildMarkdown, buildPlainText } from "../../lib/transcript/markdown";

interface TranscriptToolbarProps {
  readonly transcription: Transcription;
  readonly jobId: string;
  readonly sourceUrl: string | null;
}

/** In the order they are offered: text first, then subtitles, then data. */
const FORMATS: ReadonlyArray<{ readonly id: ExportFormat; readonly label: string }> = [
  { id: "txt", label: "TXT" },
  { id: "md", label: "Markdown" },
  { id: "docx", label: "DOCX" },
  { id: "srt", label: "SRT" },
  { id: "vtt", label: "VTT" },
  { id: "json", label: "JSON" },
];

/** Export area of a finished transcript: one format, a few settings, then download or copy. */
export function TranscriptToolbar({ transcription, jobId, sourceUrl }: TranscriptToolbarProps) {
  const [chosen, setChosen] = useState<ExportSettings>(DEFAULT_EXPORT_SETTINGS);
  const [exportError, setExportError] = useState("");

  // Read after mount, so the first render never depends on the browser's storage.
  useEffect(() => setChosen(readExportSettings()), []);

  function change(changes: Partial<ExportSettings>): void {
    const next = { ...chosen, ...changes };
    setChosen(next);
    writeExportSettings(next);
    setExportError("");
  }

  // A remembered choice this transcript has no control for must not act unseen.
  const hasLines = transcription.segments.length > 0;
  const hasSpeakers = transcription.segments.some((segment) => segment.speaker !== null);
  const settings: ExportSettings = {
    ...chosen,
    layout: hasLines ? chosen.layout : "lines",
    speakers: !hasSpeakers || chosen.speakers,
  };
  const { format, timestamps, layout, speakers } = settings;
  const textSettings = hasTextSettings(format);
  const formatLabel = FORMATS.find(({ id }) => id === format)?.label ?? format;
  const downloadUrl = exportUrl(jobId, format, exportParams(settings));
  const details = detailsFor(settings, format);
  const text = { sourceUrl, timestamps, layout, details, speakers };
  // "Copied" must not stay on a button whose text has changed since, so a change starts the buttons afresh.
  const copyKey = JSON.stringify(settings);

  async function download(event: MouseEvent<HTMLAnchorElement>): Promise<void> {
    event.preventDefault();
    setExportError("");
    try {
      const response = await fetch(downloadUrl);
      if (!response.ok) {
        setExportError(await exportFailure(response));
        return;
      }
      const blob = await response.blob();
      const objectUrl = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = objectUrl;
      anchor.download = `transcript-${jobId}.${format}`;
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(objectUrl), 1500);
    } catch {
      setExportError("The export did not download. Try again.");
    }
  }

  return (
    <section className="export" aria-labelledby="export-title">
      <h2 id="export-title" className="export-title">
        Export
      </h2>

      <div className="export-row" role="radiogroup" aria-labelledby="export-format">
        <span id="export-format" className="export-label">
          Format
        </span>
        <div className="export-formats">
          {FORMATS.map(({ id, label }) => (
            <label key={id} className="export-format">
              <input type="radio" name="export-format" value={id} checked={format === id} onChange={() => change({ format: id })} />
              <span>{label}</span>
            </label>
          ))}
        </div>
      </div>

      <div className="export-row" role="group" aria-labelledby="export-settings" aria-describedby="export-note">
        <span id="export-settings" className="export-label">
          Settings
        </span>
        <div className="export-settings">
          <Setting label="Timestamps" checked={timestamps} disabled={!textSettings} onChange={(on) => change({ timestamps: on })} />
          {hasLines ? (
            <Setting
              label="Join lines into paragraphs"
              checked={layout === "paragraphs"}
              disabled={!textSettings}
              onChange={(on) => change({ layout: on ? "paragraphs" : "lines" })}
            />
          ) : null}
          <Setting
            label="Title and details"
            checked={details}
            disabled={!textSettings}
            onChange={(on) => change({ details: on })}
          />
          {hasSpeakers ? (
            <Setting
              label="Speaker labels"
              checked={speakers}
              disabled={!hasSpeakerSetting(format)}
              onChange={(on) => change({ speakers: on })}
            />
          ) : null}
        </div>
        <p id="export-note" className="export-note" aria-live="polite">
          {disabledReason(format)}
        </p>
      </div>

      <div className="export-actions">
        <a className="btn btn-primary" href={downloadUrl} download onClick={(event) => void download(event)}>
          Download {formatLabel}
        </a>
        <CopyButton
          key={`text-${copyKey}`}
          label="Copy as text"
          value={buildPlainText(transcription, text)}
          className="btn"
        />
        <CopyButton
          key={`md-${copyKey}`}
          label="Copy as Markdown"
          value={buildMarkdown(transcription, text)}
          className="btn"
        />
      </div>
      {exportError === "" ? null : (
        <p className="field-error" role="alert">
          {exportError}
        </p>
      )}

      <p className="export-credits">
        {transcription.credits_charged === 0
          ? "No credits used for this transcript."
          : `${formatCredits(transcription.credits_charged)} used. One credit covers up to 10 minutes of audio.`}
      </p>
    </section>
  );
}

interface SettingProps {
  readonly label: string;
  readonly checked: boolean;
  readonly disabled: boolean;
  readonly onChange: (checked: boolean) => void;
}

function Setting({ label, checked, disabled, onChange }: SettingProps) {
  return (
    <label className="export-setting">
      <input type="checkbox" checked={checked} disabled={disabled} onChange={(event) => onChange(event.currentTarget.checked)} />
      <span>{label}</span>
    </label>
  );
}

/** Why some settings are off for this format. The copy buttons use every setting as it is shown. */
function disabledReason(format: ExportFormat): string {
  switch (format) {
    case "txt":
    case "md":
    case "docx":
      return "";
    case "srt":
    case "vtt":
      return "Subtitles always carry times. Copied text still follows the settings as shown here.";
    case "json":
      return "JSON always carries everything, times included. Copied text still follows the settings as shown here.";
    default: {
      const unreachable: never = format;
      throw new Error(`Unhandled export format: ${String(unreachable)}`);
    }
  }
}

async function exportFailure(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as { error?: { message?: string } };
    if (typeof body.error?.message === "string" && body.error.message !== "") return body.error.message;
  } catch {
    return "This export is not available on the current plan.";
  }
  return "This export is not available on the current plan.";
}
