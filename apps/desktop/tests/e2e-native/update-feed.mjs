#!/usr/bin/env node
// A local, signed update feed and signed components manifest for the native E2E run of the
// updater (plan 7.5). Nothing here is the product's: the keys are throw-away Ed25519 keys made in
// memory by `prepare`, used to sign every file up front, and then dropped (never written). Only
// the public halves leave this process:
//   - the Tauri updater key goes into a temporary `tauri build --config <file>` JSON (never
//     committed; the shipping tauri.conf.json keeps its placeholder), and
//   - the manifest key goes into the debug build's test seam file (MSD_TEST_SEAMS), never into
//     the compiled-in slot.
//
//   node tests/e2e-native/update-feed.mjs prepare --dir <feed dir> --port <port> [--version 9.9.9]
//   node tests/e2e-native/update-feed.mjs serve --dir <feed dir> --port <port>
//
// `serve` answers on 127.0.0.1 only. GET /scenario/<name> switches what /latest.json and
// /components.json return (scenarios below); every request is logged to <dir>/requests.jsonl.
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";

const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};

/** A minisign key pair in memory (Ed25519), with minisign's text encodings. */
export function minisignKey() {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const pk = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
  const keyId = randomBytes(8);
  const keyIdHex = Buffer.from(keyId).reverse().toString("hex").toUpperCase();
  const keyLine = Buffer.concat([Buffer.from("Ed"), keyId, pk]).toString("base64");
  const publicFile = `untrusted comment: minisign public key: ${keyIdHex}\n${keyLine}\n`;
  return {
    keyLine,
    publicFile,
    /** minisign pre-hashed signature file text (BLAKE2b-512 of the data, then Ed25519). */
    signFile(data, fileName, version = null) {
      const digest = createHash("blake2b512").update(data).digest();
      const sig = sign(null, digest, privateKey);
      // The Tauri CLI adds `version:` (tauri.conf.json sets requireSignedVersion).
      const trusted = `timestamp:${Math.floor(Date.now() / 1000)}\tfile:${fileName}${version ? `\tversion:${version}` : ""}`;
      const global = sign(null, Buffer.concat([sig, Buffer.from(trusted)]), privateKey);
      return [
        "untrusted comment: signature from a throw-away test key",
        Buffer.concat([Buffer.from("ED"), keyId, sig]).toString("base64"),
        `trusted comment: ${trusted}`,
        global.toString("base64"),
        "",
      ].join("\n");
    },
  };
}

const utc = (ms) => new Date(ms).toISOString().replace(/\.\d{3}Z$/, "Z");

function prepare(dir, port, version) {
  mkdirSync(dir, { recursive: true });
  const base = `http://127.0.0.1:${port}`;
  const updater = minisignKey();
  const manifestKey = minisignKey();
  // The "installer": bytes that are not a program. The run never installs it (the app quits
  // with --quit-running, which never starts an installer); only download and signature count.
  const installer = Buffer.concat([Buffer.from("MSD-E2E-NOT-AN-INSTALLER\n"), randomBytes(256 * 1024)]);
  const installerName = `MuteScrollDesktop_${version}_x64-setup.exe`;
  writeFileSync(path.join(dir, installerName), installer);
  const goodSig = Buffer.from(updater.signFile(installer, installerName, version)).toString("base64");
  const otherBytes = Buffer.concat([installer, Buffer.from("tampered")]);
  const badSig = Buffer.from(updater.signFile(otherBytes, installerName, version)).toString("base64");
  // Signed for another version than the feed announces: refused as well.
  const otherVersionSig = Buffer.from(updater.signFile(installer, installerName, "9.9.8")).toString("base64");
  const latest = (rollout, signature) => ({
    version,
    notes: "E2E test update",
    pub_date: utc(Date.now()),
    rollout_pct: rollout,
    platforms: { "windows-x86_64": { signature, url: `${base}/${installerName}` } },
  });
  const scenarios = {
    // Primary feed, rollout 0 %: this install's bucket is not in it yet.
    rollout0: { latest: latest(0, goodSig) },
    // Rollout 100 %: downloads and verifies, then waits to install on close.
    rollout100: { latest: latest(100, goodSig) },
    // A signature made over other bytes: refused.
    badsig: { latest: latest(100, badSig) },
    otherversion: { latest: latest(100, otherVersionSig) },
  };
  for (const [name, s] of Object.entries(scenarios)) {
    writeFileSync(path.join(dir, `latest-${name}.json`), JSON.stringify(s.latest, null, 1));
  }
  // Signed manifests (plan 7.5 fields). `blocked` blocks this version; `plain` blocks nothing.
  const now = Date.now();
  const manifest = (extra) => ({
    schema: 1,
    issued_at: utc(now - 60_000),
    expires: utc(now + 30 * 86_400_000),
    ...extra,
  });
  const manifests = {
    plain: manifest({}),
    blocked: manifest({ blocked_versions: [process.env.MSD_E2E_APP_VERSION || "0.1.0"] }),
  };
  for (const [name, m] of Object.entries(manifests)) {
    const bytes = Buffer.from(JSON.stringify(m, null, 1));
    writeFileSync(path.join(dir, `components-${name}.json`), bytes);
    writeFileSync(path.join(dir, `components-${name}.json.minisig`), manifestKey.signFile(bytes, "components.json"));
  }
  const config = {
    plugins: {
      updater: {
        pubkey: Buffer.from(updater.publicFile).toString("base64"),
        endpoints: [`${base}/latest.json`, `${base}/fallback.json`],
      },
    },
  };
  writeFileSync(path.join(dir, "tauri-test-config.json"), JSON.stringify(config, null, 1));
  const seams = { manifest_pubkey: manifestKey.keyLine, manifest_url: `${base}/components.json` };
  writeFileSync(path.join(dir, "seams-manifest.json"), JSON.stringify(seams, null, 1));
  writeFileSync(path.join(dir, "state.json"), JSON.stringify({ latest: "rollout0", manifest: "plain" }));
  console.log(JSON.stringify({ dir, base, installerName, installerBytes: installer.length, scenarios: Object.keys(scenarios), manifests: Object.keys(manifests) }));
}

function serve(dir, port) {
  const statePath = path.join(dir, "state.json");
  const state = () => JSON.parse(readFileSync(statePath, "utf8"));
  const log = (entry) => appendFileSync(path.join(dir, "requests.jsonl"), JSON.stringify({ at: new Date().toISOString(), ...entry }) + "\n");
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    log({ method: req.method, path: url.pathname, ua: req.headers["user-agent"] || "" });
    const send = (code, body, type = "application/json") => {
      res.writeHead(code, { "content-type": type, "content-length": Buffer.byteLength(body) });
      res.end(body);
    };
    const m = /^\/scenario\/(latest|manifest)\/([\w-]+)$/.exec(url.pathname);
    if (m) {
      const next = { ...state(), [m[1]]: m[2] };
      writeFileSync(statePath, JSON.stringify(next));
      return send(200, JSON.stringify(next));
    }
    let file = null;
    if (url.pathname === "/latest.json") file = `latest-${state().latest}.json`;
    else if (url.pathname === "/components.json") file = `components-${state().manifest}.json`;
    else if (url.pathname === "/components.json.minisig") file = `components-${state().manifest}.json.minisig`;
    else if (/^\/[\w.-]+\.exe$/.test(url.pathname)) file = url.pathname.slice(1);
    if (!file || !existsSync(path.join(dir, file))) return send(404, "{}");
    const body = readFileSync(path.join(dir, file));
    res.writeHead(200, { "content-type": file.endsWith(".exe") ? "application/octet-stream" : "application/json", "content-length": body.length });
    res.end(body);
  });
  server.listen(Number(port), "127.0.0.1", () => console.log(`READY http://127.0.0.1:${port}`));
}

const command = process.argv[2];
const dir = path.resolve(arg("dir", "update-feed"));
const port = arg("port", "47811");
if (command === "prepare") prepare(dir, port, arg("version", "9.9.9"));
else if (command === "serve") serve(dir, port);
else if (command) {
  console.error("usage: update-feed.mjs prepare|serve --dir <dir> --port <port>");
  process.exit(2);
}
