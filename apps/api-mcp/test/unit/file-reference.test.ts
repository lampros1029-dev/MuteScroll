import { describe, expect, it } from "vitest";

import { isFileReference } from "../../src/mcp/tools/file-reference.js";

describe("isFileReference", () => {
  it.each([
    "/mnt/data/voice note.ogg",
    "/mnt/user-data/uploads/recording",
    "./memo.m4a",
    "../clips/a.mp4",
    "~/Downloads/memo.m4a",
    "C:\\Users\\me\\memo.m4a",
    "d:/recordings/talk.wav",
    "\\\\server\\share\\a.mp3",
    "sandbox:/mnt/data/note.opus",
    "file:///home/me/note.ogg",
    "attachment:memo.m4a",
    "attachment://0",
    "blob:https://chat.example.com/0b0f-11",
    "content://media/external/audio/12",
    "file-service://file-AbC123xyz",
    "file-AbC123xyz789",
    "file_00000000a1b2",
    "PTT-20261216-WA0001.opus",
    "WhatsApp Audio 2026-12-16 at 10.11.12.ogg",
    "uploads/talk.FLAC",
    "interview.mkv",
    "  memo.amr  ",
    "chat_upload",
    "user-upload",
    "attachment",
    "<attached audio>",
    "Uploaded file",
    "Voice note 12",
    "New Recording 7",
  ])("takes %j as a file", (input) => {
    expect(isFileReference(input)).toBe(true);
  });

  it.each([
    "https://example.com/talk.mp3",
    "http://127.0.0.1/talk.mp3",
    "HTTP://localhost/a.ogg",
    "https://user:pass@example.com/a.ogg",
    "ftp://example.com/video.mp4",
    "javascript:alert(1)",
    "//example.com/a.mp3",
    "example.com/clip.mp4",
    "example.com",
    "localhost:3000/clip.mp4",
    "example.com:8443/clip.mp4",
    "not a link",
    "note.txt",
    "upload.example.com",
    "audio.example.com/clip",
    "upload:clip",
    "uploading",
    ".mp3",
    "file",
    "",
    "   ",
  ])("does not take %j as a file", (input) => {
    expect(isFileReference(input)).toBe(false);
  });
});
