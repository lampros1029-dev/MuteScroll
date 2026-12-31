// @vitest-environment node
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import {
  buildLatestJson,
  componentsTotalBytes,
  DESKTOP_COMPONENTS,
  DESKTOP_RELEASE,
  desktopGate,
  formatBytes,
  formatReleaseDate,
  hashCommand,
  LATEST_JSON_CACHE_CONTROL,
  latestJsonResponse,
  releaseProblems,
  UPDATER_TARGET,
  type DesktopRelease,
} from "./desktop-release";

const PUBLISHED: DesktopRelease = {
  version: "1.0.0",
  pubDate: "2027-01-20T09:00:00Z",
  notesUrl: "https://github.com/lampros1029-dev/MuteScroll/releases/tag/desktop-v1.0.0",
  signer: "Example Publisher",
  installer: {
    fileName: "MuteScrollDesktop_1.0.0_x64-setup.exe",
    url: "https://github.com/lampros1029-dev/MuteScroll/releases/download/desktop-v1.0.0/MuteScrollDesktop_1.0.0_x64-setup.exe",
    sizeBytes: 35_000_000,
    sha256: "a".repeat(64),
    sha256SumsUrl: "https://github.com/lampros1029-dev/MuteScroll/releases/download/desktop-v1.0.0/SHA256SUMS",
    updaterSignature: "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==",
  },
  rolloutPct: 10,
};

describe("desktopGate", () => {
  it("is hidden unless a flag is exactly \"true\"", () => {
    expect(desktopGate({})).toEqual({ public: false, beta: false, visible: false });
    for (const value of ["1", "TRUE", "yes", "True", " true", ""]) {
      expect(desktopGate({ DESKTOP_PUBLIC: value, DESKTOP_BETA: value }).visible).toBe(false);
    }
  });

  it("opens for either flag and keeps them apart", () => {
    expect(desktopGate({ DESKTOP_PUBLIC: "true" })).toEqual({ public: true, beta: false, visible: true });
    expect(desktopGate({ DESKTOP_BETA: "true" })).toEqual({ public: false, beta: true, visible: true });
  });
});

describe("formatting", () => {
  it("formats sizes in decimal units", () => {
    expect(formatBytes(31_011_026)).toBe("31 MB");
    expect(formatBytes(309_855_456)).toBe("310 MB");
    expect(formatBytes(1_280_835_840)).toBe("1.3 GB");
    expect(formatBytes(512)).toBe("512 bytes");
    expect(() => formatBytes(-1)).toThrow(RangeError);
  });

  it("totals the first-run download at about 1.8 GB", () => {
    expect(componentsTotalBytes()).toBe(31_011_026 + 309_855_456 + 1_280_835_840 + 164_358_208);
    expect(formatBytes(componentsTotalBytes())).toBe("1.8 GB");
  });

  it("writes dates like the legal pages", () => {
    expect(formatReleaseDate("2027-01-20T09:00:00Z")).toBe("20 January 2027");
    expect(() => formatReleaseDate("soon")).toThrow(RangeError);
  });

  it("builds the PowerShell hash command for the file", () => {
    expect(hashCommand("MuteScrollDesktop_1.0.0_x64-setup.exe")).toBe(
      "Get-FileHash .\\MuteScrollDesktop_1.0.0_x64-setup.exe -Algorithm SHA256",
    );
  });
});

describe("release constant", () => {
  it("has no problems as committed", () => {
    expect(releaseProblems(DESKTOP_RELEASE)).toEqual([]);
  });

  it("announces nothing while no installer is published", () => {
    expect(DESKTOP_RELEASE.installer).toBeNull();
    expect(buildLatestJson(DESKTOP_RELEASE)).toBeNull();
  });

  it("accepts a well-formed published release", () => {
    expect(releaseProblems(PUBLISHED)).toEqual([]);
  });

  it("reports each broken field", () => {
    const broken: DesktopRelease = {
      ...PUBLISHED,
      version: "v1.0",
      pubDate: "20 Jan 2027",
      notesUrl: "http://example.test/notes",
      rolloutPct: 150,
      installer: {
        fileName: "setup.exe",
        url: "http://github.com/x/setup.exe",
        sizeBytes: 0,
        sha256: "ABC",
        sha256SumsUrl: "ftp://x",
        updaterSignature: " ",
      },
    };
    const problems = releaseProblems(broken);
    expect(problems).toEqual(
      expect.arrayContaining([
        expect.stringMatching(/version/),
        expect.stringMatching(/pubDate/),
        expect.stringMatching(/notesUrl/),
        expect.stringMatching(/rolloutPct/),
        expect.stringMatching(/installer name/),
        expect.stringMatching(/installer url is not https/),
        expect.stringMatching(/sha256SumsUrl/),
        expect.stringMatching(/sha256 is not/),
        expect.stringMatching(/size/),
        expect.stringMatching(/updaterSignature/),
      ]),
    );
  });

  it("needs a publish date once an installer exists", () => {
    expect(releaseProblems({ ...PUBLISHED, pubDate: null })).toContain("a published installer needs pubDate");
  });
});

describe("latest.json", () => {
  it("matches the static format tauri-plugin-updater 2.14 parses, plus rollout_pct", () => {
    const json = buildLatestJson(PUBLISHED);
    expect(json).toEqual({
      version: "1.0.0",
      notes: PUBLISHED.notesUrl,
      pub_date: "2027-01-20T09:00:00Z",
      platforms: {
        "windows-x86_64": { url: PUBLISHED.installer?.url, signature: PUBLISHED.installer?.updaterSignature },
      },
      rollout_pct: 10,
    });
    expect(UPDATER_TARGET).toBe("windows-x86_64");
  });

  it("stays silent without an updater signature or with a broken constant", () => {
    const installer = PUBLISHED.installer;
    if (installer === null) throw new Error("fixture");
    expect(buildLatestJson({ ...PUBLISHED, installer: { ...installer, updaterSignature: null } })).toBeNull();
    expect(buildLatestJson({ ...PUBLISHED, rolloutPct: -1 })).toBeNull();
  });

  it("is hidden without a flag", () => {
    expect(latestJsonResponse({}, PUBLISHED)).toBeNull();
    expect(latestJsonResponse({ DESKTOP_PUBLIC: "false" }, PUBLISHED)).toBeNull();
  });

  it("answers 204 when visible with nothing to announce, so the updater stops instead of trying the fallback", async () => {
    const response = latestJsonResponse({ DESKTOP_BETA: "true" }, DESKTOP_RELEASE);
    expect(response?.status).toBe(204);
    expect(response?.headers.get("Cache-Control")).toBe(LATEST_JSON_CACHE_CONTROL);
    expect(await response?.text()).toBe("");
  });

  it("serves the JSON with a five-minute cache", async () => {
    const response = latestJsonResponse({ DESKTOP_PUBLIC: "true" }, PUBLISHED);
    expect(response?.status).toBe(200);
    expect(response?.headers.get("Cache-Control")).toBe("public, max-age=300");
    expect(response?.headers.get("Content-Type")).toMatch(/^application\/json/);
    expect(await response?.json()).toEqual(buildLatestJson(PUBLISHED));
  });
});

describe("components table", () => {
  const manifest = fileURLToPath(new URL("../../../desktop/resources/components.toml", import.meta.url));

  /** The fields /desktop shows, read from each [[component]] block of the app's pinned manifest. */
  function manifestComponents(text: string) {
    return text
      .split(/^\[\[component\]\]\s*$/m)
      .slice(1)
      .map((block) => {
        const field = (name: string) => new RegExp(`^${name}\\s*=\\s*"([^"]*)"`, "m").exec(block)?.[1];
        const size = /^size\s*=\s*(\d+)/m.exec(block)?.[1];
        const urls = /^urls\s*=\s*\[([^\]]*)\]/m.exec(block)?.[1];
        return {
          id: field("id"),
          purpose: field("purpose"),
          sizeBytes: size === undefined ? undefined : Number(size),
          sha256: field("sha256"),
          license: field("license"),
          source: field("source"),
          madeFrom: field("model_name"),
          version: field("version"),
          file: field("file"),
          licenseUrl: field("license_url"),
          notice: field("notice"),
          urls: urls === undefined ? undefined : [...urls.matchAll(/"([^"]*)"/g)].map((match) => match[1]),
        };
      });
  }

  it("matches apps/desktop/resources/components.toml", () => {
    expect(existsSync(manifest)).toBe(true);
    const pinned = manifestComponents(readFileSync(manifest, "utf8"));
    expect(pinned.map((component) => component.id)).toEqual(DESKTOP_COMPONENTS.map((component) => component.id));
    for (const component of DESKTOP_COMPONENTS) {
      const row = pinned.find((item) => item.id === component.id);
      expect(row, component.id).toBeDefined();
      expect(row?.purpose, `${component.id} purpose`).toBe(component.purpose);
      expect(row?.sizeBytes, `${component.id} size`).toBe(component.sizeBytes);
      expect(row?.sha256, `${component.id} sha256`).toBe(component.sha256);
      expect(row?.license, `${component.id} license`).toBe(component.license);
      expect(row?.source, `${component.id} source`).toBe(component.source);
      if (row?.madeFrom !== undefined) expect(row.madeFrom, `${component.id} model`).toBe(component.madeFrom);
      // The /desktop/notices rows.
      expect(row?.version, `${component.id} version`).toBe(component.version);
      expect(row?.file, `${component.id} file`).toBe(component.file);
      expect(row?.licenseUrl, `${component.id} license_url`).toBe(component.licenseUrl);
      expect(row?.notice, `${component.id} notice`).toBe(component.notice);
      expect(row?.urls, `${component.id} urls`).toEqual(component.urls);
    }
  });
});
