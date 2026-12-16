/**
 * Upload validation (PRD 6, 14): extension allow-list, declared MIME, and magic bytes.
 * The client file name only contributes an extension; it is never used as a path.
 */

export const AUDIO_EXTENSIONS = ["mp3", "m4a", "wav", "ogg", "oga", "opus", "flac", "aac", "amr"] as const;
export const VIDEO_EXTENSIONS = ["mp4", "mov", "webm"] as const;
export const ALLOWED_EXTENSIONS = [...AUDIO_EXTENSIONS, ...VIDEO_EXTENSIONS] as const;
export type AllowedExtension = (typeof ALLOWED_EXTENSIONS)[number];

/** The accepted formats as a person reads them. OGA is the same container as OGG, so it is not listed. */
export const ACCEPTED_FORMATS = "Audio: MP3, M4A, WAV, OGG, OPUS, FLAC, AAC, AMR. Video: MP4, MOV, WebM.";

const ALLOWED_MIME_TYPES: ReadonlySet<string> = new Set([
  "video/mp4",
  "video/quicktime",
  "video/webm",
  "audio/mp4",
  "audio/x-m4a",
  "audio/m4a",
  "audio/mpeg",
  "audio/mp3",
  "audio/wav",
  "audio/x-wav",
  "audio/wave",
  "audio/vnd.wave",
  "audio/webm",
  // One Ogg file is named differently by each browser and system.
  "audio/ogg",
  "video/ogg",
  "application/ogg",
  "audio/opus",
  "audio/x-opus+ogg",
  "audio/x-vorbis+ogg",
  "audio/flac",
  "audio/x-flac",
  "audio/aac",
  "audio/aacp",
  "audio/x-aac",
  "audio/vnd.dlna.adts",
  "audio/amr",
  "audio/amr-wb",
  "audio/3gpp",
  "application/octet-stream",
  "",
]);

/** Container families recognised from the first bytes of the file. */
export type ContainerFamily = "iso-bmff" | "ebml-webm" | "mpeg-audio" | "riff-wave" | "ogg" | "flac" | "adts-aac" | "amr";

/**
 * What each extension may hold. Recorders and converters often write AAC into a `.mp3`, and an MP4 or
 * MPEG audio stream into a `.aac`; the worker reads those by content, so they are accepted.
 */
const EXTENSION_FAMILIES: Readonly<Record<AllowedExtension, readonly ContainerFamily[]>> = {
  mp4: ["iso-bmff"],
  mov: ["iso-bmff"],
  m4a: ["iso-bmff"],
  webm: ["ebml-webm"],
  mp3: ["mpeg-audio", "adts-aac"],
  wav: ["riff-wave"],
  ogg: ["ogg"],
  oga: ["ogg"],
  opus: ["ogg"],
  flac: ["flac"],
  aac: ["adts-aac", "iso-bmff", "mpeg-audio"],
  amr: ["amr"],
};

export const SNIFF_BYTES = 16;

export function extensionOf(fileName: string): AllowedExtension | null {
  const dot = fileName.lastIndexOf(".");
  if (dot < 0) return null;
  const ext = fileName.slice(dot + 1).toLowerCase();
  return (ALLOWED_EXTENSIONS as readonly string[]).includes(ext) ? (ext as AllowedExtension) : null;
}

export function isAllowedMimeType(contentType: string | undefined): boolean {
  const base = (contentType ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return ALLOWED_MIME_TYPES.has(base);
}

/** Identifies the container from its first bytes. Returns null for anything unrecognised. */
export function sniffContainer(head: Uint8Array): ContainerFamily | null {
  if (head.length >= 8 && ascii(head, 4, 8) === "ftyp") return "iso-bmff";
  if (head.length >= 4 && head[0] === 0x1a && head[1] === 0x45 && head[2] === 0xdf && head[3] === 0xa3) {
    return "ebml-webm";
  }
  if (head.length >= 4 && ascii(head, 0, 4) === "OggS") return "ogg";
  if (head.length >= 4 && ascii(head, 0, 4) === "fLaC") return "flac";
  // Covers "#!AMR\n" (narrowband) and "#!AMR-WB\n" (wideband).
  if (head.length >= 5 && ascii(head, 0, 5) === "#!AMR") return "amr";
  if (head.length >= 3 && ascii(head, 0, 3) === "ID3") return "mpeg-audio";
  if (head.length >= 2 && head[0] === 0xff) return frameSyncFamily(head[1] ?? 0);
  if (head.length >= 12 && ascii(head, 0, 4) === "RIFF" && ascii(head, 8, 12) === "WAVE") return "riff-wave";
  return null;
}

/**
 * AAC (ADTS) and MPEG audio frames start with nearly the same sync bits. The two layer bits tell them
 * apart: ADTS always has 00, which MPEG audio reserves.
 */
function frameSyncFamily(second: number): ContainerFamily | null {
  if ((second & 0xf6) === 0xf0) return "adts-aac";
  return (second & 0xe0) === 0xe0 && (second & 0x06) !== 0 ? "mpeg-audio" : null;
}

/** Length of the ID3v2 tag at the start of the file, header and footer included. Null when there is none. */
export function id3TagLength(head: Uint8Array): number | null {
  if (head.length < 10 || ascii(head, 0, 3) !== "ID3") return null;
  // The size is four bytes of seven bits each.
  const size = head.subarray(6, 10).reduce((total, byte) => total * 128 + (byte & 0x7f), 0);
  const footer = ((head[5] ?? 0) & 0x10) !== 0 ? 10 : 0;
  return 10 + size + footer;
}

/**
 * The container of a file that starts with an ID3 tag, from the bytes right after the tag. The tag
 * belongs to MP3, but AAC and FLAC files carry it too. Padding or junk there is common in MP3 files,
 * so anything unrecognised is still taken as MP3.
 */
export function familyBehindId3(afterTag: Uint8Array): ContainerFamily {
  const family = sniffContainer(afterTag);
  return family === "adts-aac" || family === "flac" ? family : "mpeg-audio";
}

/** True when the extension may hold the sniffed container (e.g. `.mp3` is never an MP4 file). */
export function containerMatchesExtension(ext: AllowedExtension, family: ContainerFamily): boolean {
  return EXTENSION_FAMILIES[ext].includes(family);
}

function ascii(bytes: Uint8Array, start: number, end: number): string {
  return String.fromCharCode(...bytes.subarray(start, end));
}
