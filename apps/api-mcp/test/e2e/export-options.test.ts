import { describe, expect, it } from "vitest";

import { FakeWorker } from "../helpers/fake-worker.js";
import { sampleUrl, transcriptFixture } from "../helpers/fixtures.js";
import type { RunningServer } from "../helpers/harness.js";
import { STORE_MODES } from "../helpers/postgres.js";
import { api, sessionHeaders, signUp, type AccountSession } from "../helpers/rest.js";
import { serverStarter } from "../helpers/suite.js";
import { unzip } from "../helpers/unzip.js";

const WORKER = new FakeWorker(async () => ({
  ...transcriptFixture(),
  transcript_text: "[00:00] Speaker 1: Hello there\n[00:02] Speaker 1: You owe $10",
  segments: [
    { start: 0, end: 2, speaker: "Speaker 1", text: "Hello there" },
    { start: 2, end: 4, speaker: "Speaker 1", text: "You owe $10" },
  ],
}));

async function exportPath(server: RunningServer, session?: AccountSession): Promise<string> {
  const headers = session === undefined ? {} : sessionHeaders(session);
  const made = await api(server, "/v1/transcriptions", { method: "POST", headers, json: { url: sampleUrl("exportopts1") } });
  expect(made.status).toBe(200);
  return `/v1/transcriptions/${made.body.job_id}/export`;
}

describe.each(STORE_MODES)("export options on $name stores", (mode) => {
  const start = serverStarter(mode);

  it("applies each query parameter to the file", async () => {
    const server = await start({}, WORKER);
    const path = await exportPath(server);
    const text = async (query: string): Promise<string> => {
      const result = await api(server, `${path}?${query}`);
      expect(result.status).toBe(200);
      return result.text;
    };
    expect(await text("format=txt")).toBe("[00:00] Speaker 1: Hello there\n[00:02] Speaker 1: You owe $10\n");
    expect(await text("format=txt&timestamps=off")).toBe("Speaker 1: Hello there\nSpeaker 1: You owe $10\n");
    expect(await text("timestamps=off&layout=paragraphs&speakers=off")).toBe("Hello there You owe $10\n");
    expect(await text("format=txt&details=on")).toMatch(/^Demo\npublic video · by Someone · .*\n\n\[00:00\] Speaker 1: Hello there\n/);
    expect(await text("format=md&details=off&timestamps=off&speakers=off")).toBe("Hello there\n\nYou owe $10\n");
    expect(await text("format=srt&timestamps=off&speakers=off")).toBe(
      "1\n00:00:00,000 --> 00:00:02,000\nHello there\n\n2\n00:00:02,000 --> 00:00:04,000\nYou owe $10\n",
    );
  });

  it("sends a Word file that opens", async () => {
    const server = await start({}, WORKER);
    const path = await exportPath(server);
    const response = await fetch(`${server.baseUrl}${path}?format=docx&details=on&timestamps=off&layout=paragraphs`);
    expect(response.status).toBe(200);
    const xml = unzip(Buffer.from(await response.arrayBuffer()).toString("latin1")).get("word/document.xml")?.toString("utf8") ?? "";
    expect(xml).toContain("Speaker 1: Hello there You owe $10");
    expect(xml).toContain("method asr");
    expect(xml).not.toContain("[00:00]");
  });

  it("answers 400 invalid_request and names the parameter for an unknown value", async () => {
    const server = await start({}, WORKER);
    const path = await exportPath(server);
    for (const [query, message] of [
      ["timestamps=no", "timestamps must be one of on, off."],
      ["layout=table", "layout must be one of lines, paragraphs."],
      ["details=", "details must be one of on, off."],
      ["format=json&speakers=1", "speakers must be one of on, off."],
    ] as const) {
      const result = await api(server, `${path}?${query}`);
      expect(result.status).toBe(400);
      expect(result.body.error).toMatchObject({ code: "invalid_request", message });
    }
  });

  it("keeps the Free plan on txt, with every option", async () => {
    const server = await start({}, WORKER);
    const account = await signUp(server);
    const path = await exportPath(server, account);
    const options = "timestamps=off&layout=paragraphs&details=on&speakers=off";
    const txt = await api(server, `${path}?format=txt&${options}`, { headers: { cookie: account.cookie } });
    expect(txt.status).toBe(200);
    expect(txt.text).toMatch(/^Demo\n.*\n\nHello there You owe \$10\n$/);
    const md = await api(server, `${path}?format=md&${options}`, { headers: { cookie: account.cookie } });
    expect(md.status).toBe(403);
    expect(md.body.error.code).toBe("plan_required");
  });

  it("says in the file how far a partial transcript goes", async () => {
    const server = await start({}, new FakeWorker(async () => ({ ...transcriptFixture(8043), transcribed_seconds: 600 })));
    const path = await exportPath(server);
    const json = await api(server, `${path}?format=json`);
    expect(json.body.partial).toEqual({ transcribed_seconds: 600, total_seconds: 8043, limited_by: "length" });
    expect((await api(server, `${path}?format=md`)).text).toContain("duration 02:14:03 · first 00:10:00 of 02:14:03\n");
    expect((await api(server, `${path}?format=txt&details=on`)).text).toContain("first 00:10:00 of 02:14:03\n\n");
  });
});
