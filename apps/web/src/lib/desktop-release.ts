/**
 * MuteScroll Desktop release data for /desktop and /desktop/latest.json.
 *
 * One constant, edited by the release step and nothing else. Until a build is published,
 * `installer` is null: the page then says the download is not out yet, and the update feed
 * answers 204 (no update) instead of pointing the app at a file that does not exist.
 *
 * Both routes stay hidden (404) unless the service sets DESKTOP_PUBLIC=true or DESKTOP_BETA=true
 * at run time. The flags are read per request, so flipping one does not need a rebuild.
 */

/** GitHub repository that hosts the installer, the runtime and the model mirror (D7). */
export const DESKTOP_REPO_URL = "https://github.com/lampros1029-dev/MuteScroll";

/** File types the desktop app imports. Kept apart from `lib/upload.ts`, which lists web upload formats. */
export const DESKTOP_IMPORT_FORMATS_LABEL = "TXT, Markdown, SRT, VTT, JSON and DOCX";

/** Updater target key that tauri-plugin-updater 2.14 looks up for a 64-bit Windows build. */
export const UPDATER_TARGET = "windows-x86_64";

export interface DesktopInstaller {
  /** e.g. MuteScrollDesktop_1.0.0_x64-setup.exe */
  readonly fileName: string;
  /** https download address of the installer (a GitHub release asset). */
  readonly url: string;
  readonly sizeBytes: number;
  /** Lowercase hex SHA-256 of the installer file. */
  readonly sha256: string;
  /** https address of SHA256SUMS for the same release. */
  readonly sha256SumsUrl: string;
  /**
   * Tauri updater signature (contents of the .sig file). Null until the updater keys exist
   * (operator gate D16); while null, the update feed announces nothing.
   */
  readonly updaterSignature: string | null;
}

export interface DesktopRelease {
  /** Semantic version without a leading "v". */
  readonly version: string;
  /** RFC 3339 publish time, or null before the first publish. */
  readonly pubDate: string | null;
  /** Release notes address, sent as `notes` in latest.json. */
  readonly notesUrl: string;
  /** Code-signing publisher name shown by Windows, or null while builds are unsigned (D5). */
  readonly signer: string | null;
  /** Null until an installer is published. */
  readonly installer: DesktopInstaller | null;
  /** Share of installs (0–100) that take this version as an automatic update (plan 7.5). */
  readonly rolloutPct: number;
}

export interface DesktopComponent {
  readonly id: "runtime" | "embed" | "answers" | "rerank";
  readonly name: string;
  /** What it does, in plain words. */
  readonly purpose: string;
  /** The third-party project or model the file comes from. */
  readonly madeFrom: string;
  readonly sizeBytes: number;
  readonly sha256: string;
  readonly license: string;
  /** Download host (D11: GitHub and Hugging Face may be named). */
  readonly source: "github.com" | "huggingface.co";
  /** When the app needs it. */
  readonly neededFor: string;
  /** The pinned build or model revision, as components.toml writes it (/desktop/notices). */
  readonly version: string;
  /** File name the app downloads. */
  readonly file: string;
  /** Where the licence (and, for a model, the model card) can be read. */
  readonly licenseUrl: string;
  /** Copyright lines the licence asks to keep with it (`notice` in components.toml). */
  readonly notice?: string;
  /** Pinned download addresses, in the order the app tries them. */
  readonly urls: readonly string[];
}

/**
 * The four files the app downloads on first run. Mirrors `apps/desktop/resources/components.toml`;
 * `desktop-release.test.ts` fails if the two drift apart.
 */
export const DESKTOP_COMPONENTS: readonly DesktopComponent[] = [
  {
    id: "runtime",
    name: "Answer engine",
    purpose: "Runs the search and answer models on this PC.",
    madeFrom: "llama.cpp",
    sizeBytes: 31_011_026,
    sha256: "1cdabd064494ce60e818d11f43eef7898f0ac84f5bbfb867a8ef41d34624acd1",
    license: "MIT",
    source: "github.com",
    neededFor: "Meaning search and answers",
    version: "b13465",
    file: "llama-b13465-bin-win-vulkan-x64.zip",
    licenseUrl: "https://github.com/ggml-org/llama.cpp/blob/b13465/LICENSE",
    urls: ["https://github.com/ggml-org/llama.cpp/releases/download/b13465/llama-b13465-bin-win-vulkan-x64.zip"],
  },
  {
    id: "embed",
    name: "Meaning search",
    purpose: "Finds passages by meaning, not only by the words.",
    madeFrom: "EmbeddingGemma-2",
    sizeBytes: 309_855_456,
    sha256: "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135",
    license: "Apache-2.0",
    source: "huggingface.co",
    neededFor: "Meaning search",
    version: "embeddinggemma-2 Q8_0 @ 6ea3e3a",
    file: "embeddinggemma-2-Q8_0.gguf",
    licenseUrl: "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF",
    urls: [
      "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/embeddinggemma-2-Q8_0.gguf",
    ],
  },
  {
    id: "answers",
    name: "Answer model",
    purpose: "Writes short answers from your transcripts, with timestamps.",
    madeFrom: "Qwen3.5-2B",
    sizeBytes: 1_280_835_840,
    sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
    license: "Apache-2.0",
    source: "huggingface.co",
    neededFor: "Answers and summaries",
    version: "Qwen3.5-2B Q4_K_M @ f6d5376",
    file: "Qwen3.5-2B-Q4_K_M.gguf",
    licenseUrl: "https://huggingface.co/Qwen/Qwen3.5-2B/blob/main/LICENSE",
    urls: [
      "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf",
    ],
  },
  {
    id: "rerank",
    name: "Better ranking",
    purpose: "Puts the closest passages first.",
    madeFrom: "multilingual-reranker-small",
    sizeBytes: 164_358_208,
    sha256: "fdc769dc038e490edba23cb6313c96d7272e93e7be5945487fb7f136af27478d",
    license: "Apache-2.0",
    source: "huggingface.co",
    neededFor: "The order of search results",
    version: "multilingual-reranker-small v1.2 Q8_0 @ a0e2e10",
    file: "multilingual-reranker-small-v1.2-Q8_0.gguf",
    licenseUrl: "https://huggingface.co/Horizon-Labs/multilingual-reranker-small",
    notice:
      "Copyright 2026 Horizon Labs. Fine-tuned from mmBERT-small, copyright (c) the mmBERT authors (Johns Hopkins University CLSP), MIT licence. Converted to GGUF by Q-P1NG.",
    urls: [
      "https://huggingface.co/Q-P1NG/multilingual-reranker-small-GGUF/resolve/a0e2e10622415f99f31393a13e22c9fb53a2f08e/multilingual-reranker-small-v1.2-Q8_0.gguf",
    ],
  },
];

export interface RequirementRow {
  readonly item: string;
  readonly minimum: string;
  readonly recommended: string;
}

/** Plan 8.2 and D14. A graphics card is optional: answers run on the processor without one. */
export const DESKTOP_REQUIREMENTS: readonly RequirementRow[] = [
  { item: "Windows", minimum: "Windows 10 22H2 (works; Windows 11 recommended)", recommended: "Windows 11" },
  { item: "Processor", minimum: "64-bit x64, 4 cores", recommended: "64-bit x64, 6 cores or more" },
  { item: "Memory", minimum: "8 GB", recommended: "16 GB" },
  { item: "Graphics", minimum: "Not needed", recommended: "A 4–6 GB graphics card with Vulkan, for faster answers" },
  { item: "Free disk space", minimum: "6 GB", recommended: "12 GB" },
];

/**
 * Current release. No installer is published yet: the first build is still being tested,
 * it is not code-signed (D5), and the updater keys do not exist (D16).
 */
export const DESKTOP_RELEASE: DesktopRelease = {
  version: "0.1.0",
  pubDate: null,
  notesUrl: `${DESKTOP_REPO_URL}/releases`,
  signer: null,
  installer: null,
  rolloutPct: 0,
};

// ---------- Visibility ----------

export type DesktopEnv = Readonly<Record<string, string | undefined>>;

export interface DesktopGate {
  /** DESKTOP_PUBLIC=true: the page is public and may be indexed. */
  readonly public: boolean;
  /** DESKTOP_BETA=true: the page renders for testers who have the address, never indexed. */
  readonly beta: boolean;
  /** Either flag is on. */
  readonly visible: boolean;
}

/** Only the exact string "true" turns a flag on. Read at request time, never at build time. */
export function desktopGate(env: DesktopEnv = process.env): DesktopGate {
  const isPublic = env.DESKTOP_PUBLIC === "true";
  const beta = env.DESKTOP_BETA === "true";
  return { public: isPublic, beta, visible: isPublic || beta };
}

// ---------- Formatting ----------

/** Decimal units, one decimal for gigabytes: 31 MB, 310 MB, 1.3 GB. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) throw new RangeError(`not a size: ${bytes}`);
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  if (bytes >= 1e3) return `${Math.round(bytes / 1e3)} KB`;
  return `${bytes} bytes`;
}

/** Total first-run download: every component. */
export function componentsTotalBytes(components: readonly DesktopComponent[] = DESKTOP_COMPONENTS): number {
  return components.reduce((sum, component) => sum + component.sizeBytes, 0);
}

/** "23 December 2026", the date style of the legal pages. */
export function formatReleaseDate(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) throw new RangeError(`not a date: ${iso}`);
  return new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" }).format(date);
}

/** The PowerShell line a visitor runs to check the installer they downloaded. */
export function hashCommand(fileName: string): string {
  return `Get-FileHash .\\${fileName} -Algorithm SHA256`;
}

// ---------- Validation ----------

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const SHA256 = /^[0-9a-f]{64}$/;
const RFC3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/;
const INSTALLER_NAME = /^MuteScrollDesktop_[0-9A-Za-z.+-]+_x64-setup\.exe$/;

function httpsUrl(value: string): URL | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" ? url : null;
  } catch {
    return null;
  }
}

/** Every problem with a release constant, or an empty list. The test suite runs this on DESKTOP_RELEASE. */
export function releaseProblems(release: DesktopRelease): string[] {
  const problems: string[] = [];
  if (!SEMVER.test(release.version)) problems.push(`version "${release.version}" is not semantic`);
  if (httpsUrl(release.notesUrl) === null) problems.push("notesUrl is not https");
  if (!Number.isInteger(release.rolloutPct) || release.rolloutPct < 0 || release.rolloutPct > 100) {
    problems.push("rolloutPct must be an integer from 0 to 100");
  }
  if (release.pubDate !== null && (!RFC3339.test(release.pubDate) || Number.isNaN(Date.parse(release.pubDate)))) {
    problems.push("pubDate is not RFC 3339");
  }
  if (release.signer !== null && release.signer.trim() === "") problems.push("signer is empty");

  const installer = release.installer;
  if (installer === null) return problems;
  if (release.pubDate === null) problems.push("a published installer needs pubDate");
  if (!INSTALLER_NAME.test(installer.fileName)) problems.push(`installer name "${installer.fileName}" is unexpected`);
  if (!installer.fileName.includes(`_${release.version}_`)) problems.push("installer name does not carry the version");
  const url = httpsUrl(installer.url);
  if (url === null) problems.push("installer url is not https");
  else if (!url.pathname.endsWith(`/${installer.fileName}`)) problems.push("installer url does not end with the file name");
  if (httpsUrl(installer.sha256SumsUrl) === null) problems.push("sha256SumsUrl is not https");
  if (!SHA256.test(installer.sha256)) problems.push("installer sha256 is not 64 lowercase hex characters");
  if (!Number.isInteger(installer.sizeBytes) || installer.sizeBytes <= 0) problems.push("installer size is not positive");
  if (installer.updaterSignature !== null && installer.updaterSignature.trim() === "") {
    problems.push("updaterSignature is empty");
  }
  return problems;
}

// ---------- Update feed ----------

/** Tauri v2 static update JSON, plus `rollout_pct` (plan 7.5; the updater ignores unknown fields). */
export interface TauriLatestJson {
  readonly version: string;
  readonly notes: string;
  readonly pub_date: string;
  readonly platforms: Readonly<Record<typeof UPDATER_TARGET, { readonly url: string; readonly signature: string }>>;
  readonly rollout_pct: number;
}

/**
 * The update document, or null when nothing can be announced yet: no installer, no updater
 * signature, no publish date, or a release constant with problems.
 */
export function buildLatestJson(release: DesktopRelease): TauriLatestJson | null {
  const installer = release.installer;
  if (installer === null || installer.updaterSignature === null || release.pubDate === null) return null;
  if (releaseProblems(release).length > 0) return null;
  return {
    version: release.version,
    notes: release.notesUrl,
    pub_date: release.pubDate,
    platforms: { [UPDATER_TARGET]: { url: installer.url, signature: installer.updaterSignature } },
    rollout_pct: release.rolloutPct,
  };
}

export const LATEST_JSON_CACHE_CONTROL = "public, max-age=300";

/**
 * The /desktop/latest.json answer.
 * - Hidden (no flag): null, and the route serves 404.
 * - Visible with nothing to announce: 204 No Content. tauri-plugin-updater 2.14 reads 204 as
 *   "no update" and stops there; a 404 would send it on to the fallback endpoint instead.
 * - Otherwise: 200 with the Tauri JSON.
 */
export function latestJsonResponse(env: DesktopEnv, release: DesktopRelease): Response | null {
  if (!desktopGate(env).visible) return null;
  const body = buildLatestJson(release);
  if (body === null) {
    return new Response(null, { status: 204, headers: { "Cache-Control": LATEST_JSON_CACHE_CONTROL } });
  }
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "Content-Type": "application/json; charset=utf-8", "Cache-Control": LATEST_JSON_CACHE_CONTROL },
  });
}
