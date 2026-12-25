/** Sizes, speeds and times for the shell screens, in English or Greek. */
import { localeFor, type UiLanguage } from "../theme";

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
  const value = typeof bytes === "number" && Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (value >= GB) {
    const gb = value / GB;
    return `${number(gb, language, gb < 10 ? 1 : 0)} GB`;
  }
  if (value >= MB) {
    return `${number(Math.round(value / MB), language, 0)} MB`;
  }
  if (value >= KB) {
    return `${number(Math.round(value / KB), language, 0)} KB`;
  }
  return `${number(value, language, 0)} B`;
}

/** "12.4 MB/s" or "12,4 MB/s". */
export function formatSpeed(bytesPerSecond: number | null | undefined, language: UiLanguage): string {
  const value = typeof bytesPerSecond === "number" && bytesPerSecond > 0 ? bytesPerSecond : 0;
  if (value >= MB) {
    return `${number(value / MB, language, 1)} MB/s`;
  }
  if (value >= KB) {
    return `${number(Math.round(value / KB), language, 0)} KB/s`;
  }
  return `${number(Math.round(value), language, 0)} B/s`;
}

/** "1 min 10 s" (row) — exact enough for one download. */
export function formatDuration(seconds: number, language: UiLanguage): string {
  const total = Math.max(0, Math.round(seconds));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const units =
    language === "el" ? { h: "ώρ.", m: "λεπ.", s: "δευτ." } : { h: "h", m: "min", s: "s" };
  if (hours > 0) {
    return minutes > 0 ? `${hours} ${units.h} ${minutes} ${units.m}` : `${hours} ${units.h}`;
  }
  if (minutes > 0) {
    return secs > 0 ? `${minutes} ${units.m} ${secs} ${units.s}` : `${minutes} ${units.m}`;
  }
  return `${secs} ${units.s}`;
}

/** "about 3 min" (header) — rounded up to whole minutes after the first minute. */
export function formatAbout(seconds: number, language: UiLanguage): string {
  const total = Math.max(0, Math.round(seconds));
  if (total < 60) {
    return language === "el" ? "λιγότερο από 1 λεπτό" : "less than 1 min";
  }
  const minutes = Math.ceil(total / 60);
  if (minutes >= 90) {
    const hours = Math.round((minutes / 60) * 10) / 10;
    return language === "el"
      ? `περίπου ${number(hours, language, 1)} ώρες`
      : `about ${number(hours, language, 1)} h`;
  }
  return language === "el" ? `περίπου ${minutes} λεπτά` : `about ${minutes} min`;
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
