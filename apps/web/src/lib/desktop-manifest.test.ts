// @vitest-environment node
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { GET as getJson } from "../app/desktop/components.json/route";
import { GET as getMinisig } from "../app/desktop/components.json.minisig/route";
import {
  MANIFEST_PUBLIC_KEY,
  MAX_MANIFEST_BYTES,
  manifestProblem,
  manifestResponse,
  type SignedManifest,
} from "./desktop-manifest";
import { SIGNED_MANIFEST } from "./desktop-manifest-data";

const VISIBLE = { DESKTOP_BETA: "true" };
const b64 = (data: Buffer | string) => Buffer.from(data).toString("base64");

/** A throw-away key and the same file layout as apps/desktop/tools/manifest-sign writes. */
function signer(id = "testkey1") {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from(id, "latin1");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  return {
    publicKey: b64(Buffer.concat([Buffer.from("Ed"), keyId, raw])),
    sign(json: string): SignedManifest {
      const signature = sign(null, createHash("blake2b512").update(json).digest(), privateKey);
      const comment = "timestamp:1798102800\tfile:components.json\tprehashed";
      const global = sign(null, Buffer.concat([signature, Buffer.from(comment)]), privateKey);
      const line = b64(Buffer.concat([Buffer.from("ED"), keyId, signature]));
      const text = `untrusted comment: test\n${line}\ntrusted comment: ${comment}\n${b64(global)}\n`;
      return { json: b64(json), minisig: b64(text) };
    },
  };
}

const JSON_TEXT = '{"schema":1,"issued_at":"2027-01-20T09:00:00Z","blocked_versions":["1.0.0"]}\r\n';

describe("desktop components.json", () => {
  it("uses the key and size limit compiled into the app", () => {
    const rust = readFileSync(fileURLToPath(new URL("../../../desktop/src-tauri/src/manifest.rs", import.meta.url)), "utf8");
    expect(/PUBLIC_KEY_SLOT: &str = "([^"]+)"/.exec(rust)?.[1]).toBe(MANIFEST_PUBLIC_KEY);
    expect(rust).toContain("MAX_MANIFEST_BYTES: usize = 256 * 1024");
    expect(MAX_MANIFEST_BYTES).toBe(256 * 1024);
  });

  it("holds nothing, or a pair signed with the app's key", () => {
    if (SIGNED_MANIFEST !== null) expect(manifestProblem(SIGNED_MANIFEST)).toBeNull();
  });

  it("serves both files byte for byte once signed", async () => {
    const key = signer();
    const pair = key.sign(JSON_TEXT);
    const json = manifestResponse("json", VISIBLE, pair, key.publicKey);
    const minisig = manifestResponse("minisig", { DESKTOP_PUBLIC: "true" }, pair, key.publicKey);
    expect(json?.status).toBe(200);
    expect(json?.headers.get("Content-Type")).toMatch(/^application\/json/);
    expect(json?.headers.get("Cache-Control")).toBe("public, max-age=300");
    expect(await json?.text()).toBe(JSON_TEXT);
    expect(b64((await minisig?.text()) ?? "")).toBe(pair.minisig);
  });

  it("serves nothing while hidden or while nothing is signed", () => {
    const key = signer();
    expect(manifestResponse("json", {}, key.sign(JSON_TEXT), key.publicKey)).toBeNull();
    expect(manifestResponse("json", VISIBLE, null)).toBeNull();
  });

  it("refuses a changed list, another key and a changed comment", () => {
    const key = signer();
    const pair = key.sign(JSON_TEXT);
    expect(manifestProblem(pair, key.publicKey)).toBeNull();
    expect(manifestProblem({ ...pair, json: b64(JSON_TEXT.trim()) }, key.publicKey)).toMatch(/does not match/);
    expect(manifestProblem(pair)).toBe("signed with another key");
    expect(manifestProblem(pair, signer().publicKey)).toMatch(/does not match/);
    const comment = Buffer.from(pair.minisig, "base64").toString().replace("timestamp:1", "timestamp:2");
    expect(manifestProblem({ ...pair, minisig: b64(comment) }, key.publicKey)).toMatch(/comment/);
    expect(manifestProblem({ ...pair, minisig: b64("not a signature") }, key.publicKey)).toMatch(/not a minisign/);
    expect(manifestResponse("json", VISIBLE, { ...pair, json: b64("{}") }, key.publicKey)).toBeNull();
  });

  it("answers 404 on both addresses while the pages are hidden", () => {
    const notFound = expect.objectContaining({ digest: "NEXT_HTTP_ERROR_FALLBACK;404" });
    expect(() => getJson()).toThrow(notFound);
    expect(() => getMinisig()).toThrow(notFound);
  });
});
