import { ALLOWED_EXTENSIONS } from "../../upload/media-types.js";

/**
 * Schemes a chat host uses for a file only the person (or the host) can open. Anything else that is not
 * http(s), such as ftp: or javascript:, is a refused link and gets no upload link.
 */
const FILE_SCHEMES: ReadonlySet<string> = new Set([
  "file",
  "sandbox",
  "attachment",
  "blob",
  "content",
  "cid",
  "data",
  "file-service",
  "sediment",
]);

/** Accepted formats, plus common ones the upload page will refuse: its answer names what to convert to. */
const MEDIA_EXTENSIONS: ReadonlySet<string> = new Set([
  ...ALLOWED_EXTENSIONS,
  "3gp", "aif", "aiff", "avi", "caf", "m4b", "m4v", "mkv", "mpeg", "mpg", "mpga", "ogv", "weba", "wma", "wmv",
]);

const SCHEME = /^([a-z][a-z0-9+.-]*):/i;
const DRIVE_PATH = /^[a-z]:[\\/]/i;
/** "/mnt/a.ogg", "./a.ogg", "../a.ogg", "~/a.ogg" and "\\server\a.ogg", but not "//host/a.ogg", which is a link. */
const ROOTED_PATH = /^(?:\/(?!\/)|\.{1,2}[\\/]|~[\\/]|\\)/;
/** Ids some hosts give an attached file, for example "file-AbC123..." or "file_000000...". */
const HOST_FILE_ID = /^file[-_][a-z0-9]{8,}$/i;
/** Only letters, digits, spaces, "_", "-", brackets and quotes: no dot, slash or colon, so never a link or a host name. */
const PLAIN_WORDS = /^[\p{L}\p{M}\p{N}\s_()[\]<>"'-]{1,120}$/u;
/** Words that stand for an attached file when a host sends no name, for example "chat_upload" or "attached audio". */
const ATTACHMENT_WORDS: ReadonlySet<string> = new Set([
  "attached", "attachment", "attachments", "audio", "recording", "upload", "uploaded", "uploads", "voice",
]);

/** A placeholder for an attached file, or a recording's name without its extension ("Voice note 12"). */
function isAttachmentPlaceholder(value: string): boolean {
  if (!PLAIN_WORDS.test(value)) return false;
  return value.toLowerCase().split(/[^\p{L}\p{M}\p{N}]+/u).some((word) => ATTACHMENT_WORDS.has(word));
}

/**
 * True when the tool was given a file instead of a link: an attachment reference, a local path, a bare
 * file name or a placeholder such as "chat_upload". The text is only looked at. Nothing is opened, and it
 * is never stored or logged, because a file name can be private.
 */
export function isFileReference(input: string): boolean {
  const value = input.trim();
  if (DRIVE_PATH.test(value) || ROOTED_PATH.test(value) || HOST_FILE_ID.test(value)) return true;
  if (isAttachmentPlaceholder(value)) return true;
  const scheme = SCHEME.exec(value)?.[1]?.toLowerCase();
  if (scheme !== undefined) return FILE_SCHEMES.has(scheme);
  const [first = "", ...rest] = value.split(/[\\/]/);
  // "example.com/clip.mp4" and "//example.com/clip.mp4" are links without their https://, not folders.
  if (rest.length > 0 && (first === "" || first.includes("."))) return false;
  const name = rest.at(-1) ?? first;
  const dot = name.lastIndexOf(".");
  return dot > 0 && MEDIA_EXTENSIONS.has(name.slice(dot + 1).toLowerCase());
}
