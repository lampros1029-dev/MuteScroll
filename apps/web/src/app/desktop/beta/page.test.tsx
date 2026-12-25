// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DESKTOP_REPO_URL, type DesktopRelease } from "../../../lib/desktop-release";
import { BetaView, DIAGNOSTICS_FOLDER } from "./beta-view";
import DesktopBetaPage, { generateMetadata } from "./page";

// connection() needs a live request; the page only uses it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));
// beta-view reuses the verify box from desktop-view, which also imports the motion layer.
vi.mock("../../../components/cinematic/home-motion", () => ({ HomeMotion: () => null }));

const NOT_FOUND = { digest: "NEXT_HTTP_ERROR_FALLBACK;404" };

const PUBLISHED: DesktopRelease = {
  version: "1.0.0-beta.1",
  pubDate: "2027-01-10T09:00:00Z",
  notesUrl: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/tag/desktop-v1.0.0-beta.1",
  signer: null,
  installer: {
    fileName: "MuteScrollDesktop_1.0.0-beta.1_x64-setup.exe",
    url: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/download/desktop-v1.0.0-beta.1/MuteScrollDesktop_1.0.0-beta.1_x64-setup.exe",
    sizeBytes: 35_000_000,
    sha256: "0123456789abcdef".repeat(4),
    sha256SumsUrl: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/download/desktop-v1.0.0-beta.1/SHA256SUMS",
    updaterSignature: null,
  },
  rolloutPct: 0,
};

afterEach(() => {
  vi.unstubAllEnvs();
});

async function renderPage() {
  return render(await DesktopBetaPage());
}

function sectionText(id: string): string {
  const element = document.getElementById(id);
  if (element === null) throw new Error(`no #${id}`);
  return element.textContent ?? "";
}

describe("/desktop/beta visibility", () => {
  it("is a 404 while both flags are off", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "false");
    vi.stubEnv("DESKTOP_BETA", "");
    await expect(DesktopBetaPage()).rejects.toMatchObject(NOT_FOUND);
  });

  it("is a 404 when only DESKTOP_PUBLIC is on", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    vi.stubEnv("DESKTOP_BETA", "false");
    await expect(DesktopBetaPage()).rejects.toMatchObject(NOT_FOUND);
  });

  it("renders for DESKTOP_BETA, alone or with DESKTOP_PUBLIC, and is never indexed", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    const { unmount } = await renderPage();
    expect(screen.getByRole("heading", { level: 1, name: "MuteScroll Desktop beta" })).toBeTruthy();
    expect(screen.getByText("Private beta · this page is not listed")).toBeTruthy();
    expect((await generateMetadata()).robots).toEqual({ index: false, follow: false });
    unmount();

    vi.stubEnv("DESKTOP_PUBLIC", "true");
    await renderPage();
    expect(screen.getByRole("heading", { level: 1, name: "MuteScroll Desktop beta" })).toBeTruthy();
    expect((await generateMetadata()).robots).toEqual({ index: false, follow: false });
  });
});

describe("/desktop/beta content", () => {
  it("links the GitHub releases page for the pre-release build", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const link = screen.getByRole("link", { name: "Open the releases page" });
    expect(link.getAttribute("href")).toBe(`${DESKTOP_REPO_URL}/releases`);
    expect(sectionText("download")).toContain("Pre-release");
    expect(sectionText("download")).toContain("SHA256SUMS");
  });

  it("explains the SHA-256 check against SHA256SUMS while no installer is in the release constant", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const verify = document.getElementById("verify");
    if (verify === null) throw new Error("no verify section");
    expect(within(verify).getByText("Get-FileHash .\\MuteScrollDesktop_*_x64-setup.exe -Algorithm SHA256")).toBeTruthy();
    expect(within(verify).getByRole("button", { name: "Copy command" })).toBeTruthy();
    expect(verify.textContent).toContain("must match the line for the installer in SHA256SUMS");
    expect(verify.textContent).toContain("not code-signed");
    expect(verify.textContent).toContain("Smart App Control");
  });

  it("reuses the /desktop verify box once an installer is published", () => {
    render(<BetaView release={PUBLISHED} />);
    const verify = document.getElementById("verify");
    if (verify === null) throw new Error("no verify section");
    expect(within(verify).getByText(PUBLISHED.installer?.sha256 ?? "")).toBeTruthy();
    expect(
      within(verify).getByText("Get-FileHash .\\MuteScrollDesktop_1.0.0-beta.1_x64-setup.exe -Algorithm SHA256"),
    ).toBeTruthy();
    expect(within(verify).getByRole("link", { name: "SHA256SUMS" }).getAttribute("href")).toBe(
      PUBLISHED.installer?.sha256SumsUrl,
    );
  });

  it("says how to open the diagnostics folder and that the file stays on the PC", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const text = sectionText("diagnostics");
    for (const expected of [
      "Diagnostics stay on this PC.",
      "Create diagnostics file",
      "Open diagnostics folder",
      "Copy path",
      "If you choose to share it",
      DIAGNOSTICS_FOLDER,
    ]) {
      expect(text).toContain(expected);
    }
    expect(DIAGNOSTICS_FOLDER).toBe("%LOCALAPPDATA%\\MuteScrollDesktop\\diagnostics");
  });

  it("implies no upload and no mail anywhere on the page", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const text = document.body.textContent ?? "";
    expect(text).not.toMatch(/e-?mail|mailto|inbox|upload|automatic|telemetry|attach/i);
    expect(document.querySelector('a[href^="mailto:"]')).toBeNull();
  });

  it("links the licence and the third-party notices", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const hrefs = screen.getAllByRole("link").map((link) => link.getAttribute("href"));
    expect(hrefs).toContain("/desktop/license");
    expect(hrefs).toContain("/desktop/notices");
  });

  it("keeps the copy rules", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const text = document.body.textContent ?? "";
    expect(text).not.toMatch(/\bany\b/i);
    expect(text).not.toMatch(/[$€£]\s?\d|price|upgrade|trial|discount|checkout/i);
    expect(text).not.toMatch(/award|Grok|Developer Mode/i);
    expect(text).not.toMatch(/YouTube|TikTok|Instagram|Vimeo|Twitch|Facebook|Dailymotion/i);
    expect(text).toMatch(/free for non-commercial use/);
  });
});
