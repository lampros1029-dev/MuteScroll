import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import { MediaWorkerError } from "../../src/worker/errors.js";
import { buildCliArgs, buildWorkerEnv, SubprocessMediaWorker } from "../../src/worker/subprocess-worker.js";
import { partialFixture, transcriptFixture } from "../helpers/fixtures.js";

async function codeOf(promise: Promise<unknown>): Promise<string> {
  try {
    await promise;
  } catch (error) {
    if (error instanceof MediaWorkerError) return error.code;
    throw error;
  }
  throw new Error("expected a MediaWorkerError");
}

const request = { target: { kind: "url", url: "https://example.com/video/sample" } as const, language: "auto", maxSeconds: 60 };

describe("SubprocessMediaWorker process failures", () => {
  it("reports worker_unavailable when the interpreter cannot be started", async () => {
    const worker = new SubprocessMediaWorker({
      python: "mutescroll-no-such-interpreter-xyz",
      timeoutMs: 10_000,
      env: buildWorkerEnv(process.env),
    });
    expect(await codeOf(worker.transcribe(request))).toBe("worker_unavailable");
  });

  it("kills a slow worker and reports worker_timeout", async () => {
    const worker = new SubprocessMediaWorker({ python: process.execPath, timeoutMs: 1, env: {} });
    expect(await codeOf(worker.transcribe(request))).toBe("worker_timeout");
  });
});

describe("SubprocessMediaWorker going on from a partial transcript", () => {
  const previous = { ...partialFixture(600, 8043), transcript_text: "Στοιχίζει 1.250,50 €" };

  it("asks for it only when there is one", () => {
    expect(buildCliArgs(request)).not.toContain("--continue-stdin");
    const args = buildCliArgs({ ...request, previous });
    expect(args.indexOf("--continue-stdin")).toBeGreaterThan(0);
    expect(args.indexOf("--continue-stdin")).toBeLessThan(args.indexOf("--"));
  });

  it.skipIf(process.platform === "win32")("hands it over on stdin, whole, and survives a worker that never reads it", async () => {
    const dir = await mkdtemp(join(tmpdir(), "mutescroll-stdin-"));
    try {
      const script = async (name: string, body: string): Promise<SubprocessMediaWorker> => {
        const path = join(dir, name);
        await writeFile(path, `#!/bin/sh\n${body}\n`);
        await chmod(path, 0o755);
        return new SubprocessMediaWorker({ python: path, timeoutMs: 10_000, env: buildWorkerEnv(process.env) });
      };
      const long = { ...previous, transcript_text: "ώ".repeat(500_000) };
      expect(await (await script("echo", "cat")).transcribe({ ...request, previous: long })).toEqual(long);
      expect(await codeOf((await script("deaf", "exit 1")).transcribe({ ...request, previous: long }))).toBe("worker_failed");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

const integration = process.env["MUTESCROLL_MEDIA_INTEGRATION"] === "1";

describe.skipIf(!integration)("SubprocessMediaWorker against the real Python worker (opt-in)", () => {
  it("maps a real worker failure for a non-media file to a typed error", async () => {
    const dir = await mkdtemp(join(tmpdir(), "mutescroll-itest-"));
    try {
      const path = join(dir, "upload.mp4");
      await writeFile(path, "this is plain text, not media");
      const worker = new SubprocessMediaWorker({
        python: process.env["MEDIA_WORKER_PYTHON"] ?? "python",
        cwd: process.env["MEDIA_WORKER_DIR"],
        timeoutMs: 120_000,
        env: buildWorkerEnv(process.env),
      });
      const code = await codeOf(worker.transcribe({ target: { kind: "file", path }, language: "auto", maxSeconds: 60 }));
      expect(["media_error", "asr_error", "no_audio_track"]).toContain(code);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  }, 150_000);

  it("accepts the output of a very long recording", async () => {
    const dir = await mkdtemp(join(tmpdir(), "mutescroll-itest-"));
    try {
      // Stands in for the worker: 3 hours of three-byte letters, about 2 MiB.
      await mkdir(join(dir, "mutescroll_media"));
      await writeFile(join(dir, "mutescroll_media", "__init__.py"), "");
      const transcript = { ...transcriptFixture(10_800), transcript_text: "あ".repeat(700_000) };
      await writeFile(join(dir, "mutescroll_media", "cli.py"), `print(${JSON.stringify(JSON.stringify(transcript))})`);
      const worker = new SubprocessMediaWorker({
        python: process.env["MEDIA_WORKER_PYTHON"] ?? "python",
        cwd: dir,
        timeoutMs: 120_000,
        env: buildWorkerEnv(process.env),
      });
      expect((await worker.transcribe(request)).transcript_text).toHaveLength(700_000);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  }, 150_000);
});
