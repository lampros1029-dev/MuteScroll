import { createHash, createPublicKey, verify } from "node:crypto";

import { desktopGate, type DesktopEnv } from "./desktop-release";

/**
 * The signed list that can block a faulty app version or component (plan 7.5), served at
 * /desktop/components.json and /desktop/components.json.minisig. The app fetches both with each
 * update check and ignores a list whose signature is not from its compiled-in key.
 *
 * The files are signed offline by the operator. The site only passes the exact bytes on, and
 * serves nothing when the pair does not verify.
 */

/** Public half of the manifest key. Same line as `PUBLIC_KEY_SLOT` in apps/desktop/src-tauri/src/manifest.rs. */
export const MANIFEST_PUBLIC_KEY = "RWTEOP0OQlBa/60QU/p2LMy6toZwyHiOkCl5rn4NuUSMTLIN1cMEhj4U";

/** Largest file the app accepts (`MAX_MANIFEST_BYTES`). */
export const MAX_MANIFEST_BYTES = 256 * 1024;

export const MANIFEST_CACHE_CONTROL = "public, max-age=300";

export interface SignedManifest {
  /** Base64 of components.json, byte for byte. */
  readonly json: string;
  /** Base64 of components.json.minisig. */
  readonly minisig: string;
}

/** DER header of an Ed25519 public key; the 32 raw key bytes follow it. */
const ED25519_SPKI = Buffer.from("302a300506032b6570032100", "hex");
const TRUSTED = "trusted comment: ";

/** Why a pair must not be served, or null when it is fine. Pre-hashed minisign ("ED") only, like the app. */
export function manifestProblem(manifest: SignedManifest, publicKey: string = MANIFEST_PUBLIC_KEY): string | null {
  const json = Buffer.from(manifest.json, "base64");
  const minisig = Buffer.from(manifest.minisig, "base64");
  if (json.length === 0 || json.length > MAX_MANIFEST_BYTES) return "components.json is empty or too large";
  if (minisig.length > MAX_MANIFEST_BYTES) return "the signature file is too large";

  const key = Buffer.from(publicKey, "base64");
  const [, signatureLine = "", trustedLine = "", globalLine = ""] = minisig.toString("utf8").split(/\r?\n/);
  const signature = Buffer.from(signatureLine, "base64");
  const global = Buffer.from(globalLine, "base64");
  if (key.length !== 42 || signature.length !== 74 || global.length !== 64 || !trustedLine.startsWith(TRUSTED)) {
    return "the signature file is not a minisign signature";
  }
  if (signature.toString("latin1", 0, 2) !== "ED") return "the signature is not pre-hashed";
  if (!signature.subarray(2, 10).equals(key.subarray(2, 10))) return "signed with another key";

  const spki = createPublicKey({ key: Buffer.concat([ED25519_SPKI, key.subarray(10)]), format: "der", type: "spki" });
  const raw = signature.subarray(10);
  const digest = createHash("blake2b512").update(json).digest();
  if (!verify(null, digest, spki, raw)) return "the signature does not match components.json";
  const comment = Buffer.from(trustedLine.slice(TRUSTED.length), "utf8");
  if (!verify(null, Buffer.concat([raw, comment]), spki, global)) return "the trusted comment was changed";
  return null;
}

/**
 * The answer for either file, or null for a 404: while the desktop pages are hidden, while nothing
 * is signed, or when the pair does not verify. The app reads a 404 as "no list" and keeps the last
 * good one; a 204 would look like an empty list with a bad signature.
 */
export function manifestResponse(
  file: "json" | "minisig",
  env: DesktopEnv,
  manifest: SignedManifest | null,
  publicKey: string = MANIFEST_PUBLIC_KEY,
): Response | null {
  if (!desktopGate(env).visible || manifest === null || manifestProblem(manifest, publicKey) !== null) return null;
  return new Response(new Uint8Array(Buffer.from(manifest[file], "base64")), {
    status: 200,
    headers: {
      "Content-Type": file === "json" ? "application/json; charset=utf-8" : "text/plain; charset=utf-8",
      "Cache-Control": MANIFEST_CACHE_CONTROL,
    },
  });
}
