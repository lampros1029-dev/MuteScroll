/**
 * Sizes, speeds and times for the shell screens. `Intl` writes the numbers and picks singular or
 * plural; the words and units are in the shell catalogs (`unit*`, `about*`).
 */
import { pluralForm } from "../../copy";
import { localeFor, type UiLanguage } from "../theme";
import { fill, shellStringsFor } from "./strings";

const KB = 1024;
const MB = KB * 1024;
const GB = MB * 1024;

function number(value: number, language: UiLanguage, digits: number): string {
  return new Intl.NumberFormat(localeFor(language), {
    maximumFractionDigits: digits,
    minimumFractionDigits: 0,
  }).format(value);
}

/**
 * Binary units with the labels Windows Explorer uses, so sizes match what
 * people see in File Explorer. One decimal under 10 GB ("1.6 GB", "1,6 GB").
 */
export function formatBytes(bytes: number | null | undefined, language: UiLanguage): string {
  const s = shellStringsFor(language);
  const value = typeof bytes === "number" && Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (value >= GB) {
    const gb = value / GB;
    return fill(s.unitGigabytes, { n: number(gb, language, gb < 10 ? 1 : 0) });
  }
  if (value >= MB) {
    return fill(s.unitMegabytes, { n: number(Math.round(value / MB), language, 0) });
  }
  if (value >= KB) {
    return fill(s.unitKilobytes, { n: number(Math.round(value / KB), language, 0) });
  }
  return fill(s.unitBytes, { n: number(value, language, 0) });
}

/** A whole number of gigabytes ("16 GB"), for memory and video memory. */
export function formatGigabytes(gigabytes: number, language: UiLanguage): string {
  return fill(shellStringsFor(language).unitGigabytes, { n: number(gigabytes, language, 0) });
}

/** "12.4 MB/s" or "12,4 MB/s". */
export function formatSpeed(bytesPerSecond: number | null | undefined, language: UiLanguage): string {
  const s = shellStringsFor(language);
  const value = typeof bytesPerSecond === "number" && bytesPerSecond > 0 ? bytesPerSecond : 0;
  const size =
    value >= MB
      ? fill(s.unitMegabytes, { n: number(value / MB, language, 1) })
      : value >= KB
        ? fill(s.unitKilobytes, { n: number(Math.round(value / KB), language, 0) })
        : fill(s.unitBytes, { n: number(Math.round(value), language, 0) });
  return fill(s.unitPerSecond, { size });
}

/** "1 min 10 s" (row) — exact enough for one download. */
export function formatDuration(seconds: number, language: UiLanguage): string {
  const total = Math.max(0, Math.round(seconds));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const s = shellStringsFor(language);
  const inHours = fill(s.unitHours, { n: number(hours, language, 0) });
  const inMinutes = fill(s.unitMinutes, { n: minutes });
  const inSeconds = fill(s.unitSeconds, { n: secs });
  if (hours > 0) {
    return minutes > 0 ? `${inHours} ${inMinutes}` : inHours;
  }
  if (minutes > 0) {
    return secs > 0 ? `${inMinutes} ${inSeconds}` : inMinutes;
  }
  return inSeconds;
}

/** "about 3 min" (header) — rounded up to whole minutes after the first minute. */
export function formatAbout(seconds: number, language: UiLanguage): string {
  const s = shellStringsFor(language);
  const total = Math.max(0, Math.round(seconds));
  if (total < 60) {
    return s.aboutUnderMinute;
  }
  const minutes = Math.ceil(total / 60);
  if (minutes >= 90) {
    const hours = Math.round((minutes / 60) * 10) / 10;
    const text = pluralForm(hours, language) === "one" ? s.aboutHoursOne : s.aboutHoursOther;
    return fill(text, { n: number(hours, language, 1) });
  }
  const text = pluralForm(minutes, language) === "one" ? s.aboutMinutesOne : s.aboutMinutesOther;
  return fill(text, { n: minutes });
}

/** Drive letter of a Windows path ("D:"), or null. */
export function driveOf(path: string | null | undefined): string | null {
  if (!path) {
    return null;
  }
  const match = /^([a-zA-Z]):[\\/]/.exec(path) ?? /^\\\\\?\\([a-zA-Z]):[\\/]/.exec(path);
  return match ? `${match[1].toUpperCase()}:` : null;
}

/** Whole percent, clamped to 0–100. */
export function percentOf(received: number, total: number): number {
  if (!(total > 0)) {
    return 0;
  }
  return Math.max(0, Math.min(100, Math.floor((received * 100) / total)));
}
