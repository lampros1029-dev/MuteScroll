// @vitest-environment jsdom
import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DesktopRelease } from "../../lib/desktop-release";
import { ASSISTANT_GUIDES, FAQ } from "./desktop-copy";
import { DesktopView } from "./desktop-view";
import DesktopPage, { generateMetadata } from "./page";

// connection() needs a live request; the page only uses it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));
// The motion layer needs matchMedia and layout; the content is what these tests check.
vi.mock("../../components/cinematic/home-motion", () => ({ HomeMotion: () => null }));

const NOT_FOUND = { digest: "NEXT_HTTP_ERROR_FALLBACK;404" };

const PUBLISHED: DesktopRelease = {
  version: "1.0.0",
  pubDate: "2027-01-20T09:00:00Z",
  notesUrl: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/tag/desktop-v1.0.0",
  signer: "Example Publisher",
  installer: {
    fileName: "MuteScrollDesktop_1.0.0_x64-setup.exe",
    url: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/download/desktop-v1.0.0/MuteScrollDesktop_1.0.0_x64-setup.exe",
    sizeBytes: 35_000_000,
    sha256: "0123456789abcdef".repeat(4),
    sha256SumsUrl: "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/download/desktop-v1.0.0/SHA256SUMS",
    updaterSignature: null,
  },
  rolloutPct: 0,
};

const PUBLIC_GATE = { public: true, beta: false, visible: true } as const;

afterEach(() => {
  vi.unstubAllEnvs();
});

async function renderPage() {
  const element = await DesktopPage();
  return render(element);
}

function jsonLd(): Array<Record<string, unknown>> {
  const script = document.querySelector('script[type="application/ld+json"]');
  if (script === null) throw new Error("no JSON-LD");
  return JSON.parse(script.textContent ?? "") as Array<Record<string, unknown>>;
}

describe("/desktop visibility", () => {
  it("is a 404 while both flags are off", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "false");
    vi.stubEnv("DESKTOP_BETA", "");
    await expect(DesktopPage()).rejects.toMatchObject(NOT_FOUND);
  });

  it("renders for beta testers with a not-listed badge and noindex", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    expect(screen.getByText("Private beta · this page is not listed")).toBeTruthy();
    const metadata = await generateMetadata();
    expect(metadata.robots).toEqual({ index: false, follow: false });
  });

  it("renders publicly without the badge and may be indexed", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    await renderPage();
    expect(screen.queryByText(/Private beta/)).toBeNull();
    const metadata = await generateMetadata();
    expect(metadata.robots).toBeUndefined();
    expect(metadata.alternates?.canonical).toBe("/desktop");
  });
});

describe("/desktop before the first build is published", () => {
  it("says the download is not out yet instead of linking to a missing file", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    await renderPage();
    expect(screen.getByRole("heading", { level: 1, name: "Ask your transcripts. Get the exact line, on your PC." })).toBeTruthy();
    expect(screen.getByText(/first build is being tested/).getAttribute("role")).toBe("status");
    expect(screen.queryByRole("link", { name: /Download for Windows/ })).toBeNull();
    expect(screen.getByText(/When the installer is published, its SHA-256/)).toBeTruthy();
    expect(screen.getByText(/This app is not code-signed/)).toBeTruthy();
    const app = jsonLd()[0];
    expect(app?.["@type"]).toBe("SoftwareApplication");
    expect(app).not.toHaveProperty("downloadUrl");
  });
});

describe("/desktop content", () => {
  it("shows the hero, the stack, three steps and the effort line", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    expect(screen.getByText("No account. No setup. No graphics card needed.")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "What gets downloaded" })).toBeTruthy();
    const steps = document.querySelectorAll("#steps .step");
    expect(steps).toHaveLength(3);
    expect(document.querySelectorAll("#what-you-get .rule").length).toBeGreaterThanOrEqual(5);
  });

  it("offers the download with version, size and date", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const link = screen.getByRole("link", { name: "Download for Windows (64-bit)" });
    expect(link.getAttribute("href")).toBe(PUBLISHED.installer?.url);
    expect(screen.getByText("v1.0.0 · 35 MB · 20 January 2027")).toBeTruthy();
  });

  it("lists every first-run file with size, host and licence, and the total", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const table = screen.getByRole("heading", { name: "What gets downloaded" }).closest("section");
    if (table === null) throw new Error("no section");
    const rows = within(table).getAllByRole("row");
    expect(rows).toHaveLength(5);
    const text = table.textContent ?? "";
    for (const expected of ["31 MB", "310 MB", "1.3 GB", "1.6 GB", "github.com", "huggingface.co", "MIT", "Apache-2.0"]) {
      expect(text).toContain(expected);
    }
  });

  it("lists minimum and recommended requirements", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const section = screen.getByRole("heading", { name: "System requirements" }).closest("section");
    const text = section?.textContent ?? "";
    expect(text).toContain("Windows 10 22H2 (works; Windows 11 recommended)");
    expect(text).toContain("8 GB");
    expect(text).toContain("16 GB");
    expect(text).toContain("6 GB");
    expect(text).toContain("12 GB");
    expect(text).toContain("Not needed");
  });

  it("gives the SHA-256, the publisher, the checksum file and the command to check them", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const verify = document.getElementById("verify");
    if (verify === null) throw new Error("no verify section");
    expect(within(verify).getByText(PUBLISHED.installer?.sha256 ?? "")).toBeTruthy();
    expect(within(verify).getByText("Example Publisher")).toBeTruthy();
    expect(within(verify).getByRole("link", { name: "SHA256SUMS" }).getAttribute("href")).toBe(
      PUBLISHED.installer?.sha256SumsUrl,
    );
    expect(
      within(verify).getByText("Get-FileHash .\\MuteScrollDesktop_1.0.0_x64-setup.exe -Algorithm SHA256"),
    ).toBeTruthy();
    expect(within(verify).getByText(/publisher reads Example Publisher/)).toBeTruthy();
  });

  it("states the privacy promise exactly", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    expect(
      screen.getByText("Stays on your PC unless you connect an assistant; it receives the excerpts it asks for."),
    ).toBeTruthy();
  });

  it("shows one assistant at a time", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual(ASSISTANT_GUIDES.map((guide) => guide.label));
    expect(screen.getAllByRole("tabpanel")).toHaveLength(1);
    expect(screen.getByRole("tab", { name: "Claude" }).getAttribute("aria-selected")).toBe("true");

    fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
    const panel = screen.getByRole("tabpanel");
    expect(panel.textContent).toContain("config.toml");
    expect(panel.textContent).not.toContain("Cursor's MCP settings");
    expect(panel.getAttribute("aria-labelledby")).toBe("desktop-tab-codex");

    fireEvent.keyDown(screen.getByRole("tablist"), { key: "End" });
    expect(screen.getByRole("tab", { name: "ChatGPT" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").textContent).toContain("Knowledge pack");
  });

  it("publishes SoftwareApplication and FAQPage data that match the page", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const [app, faq] = jsonLd();
    expect(app).toMatchObject({
      "@type": "SoftwareApplication",
      name: "MuteScroll Desktop",
      operatingSystem: "Windows 10, Windows 11",
      softwareVersion: "1.0.0",
      downloadUrl: PUBLISHED.installer?.url,
      fileSize: "35 MB",
      datePublished: "2027-01-20",
    });
    expect(faq?.["@type"]).toBe("FAQPage");
    const questions = (faq?.mainEntity as Array<{ name: string }>).map((entry) => entry.name);
    expect(questions).toEqual(FAQ.map((item) => item.question));
    expect(document.querySelectorAll("#faq details")).toHaveLength(FAQ.length);
  });

  it("escapes markup inside the JSON-LD", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    const script = document.querySelector('script[type="application/ld+json"]');
    expect(script?.innerHTML).not.toMatch(/<\/?[a-z]/i);
  });

  it("keeps the copy rules", () => {
    render(<DesktopView release={PUBLISHED} gate={PUBLIC_GATE} />);
    // Visible copy only: the JSON-LD carries schema.org's Offer fields, which are not page text.
    const visible = document.body.cloneNode(true) as HTMLElement;
    for (const script of visible.querySelectorAll("script")) script.remove();
    const text = visible.textContent ?? "";
    expect(text).not.toMatch(/\bany\b/i);
    expect(text).not.toMatch(/\$|€|price|upgrade|trial|discount/i);
    expect(text).not.toMatch(/award|Grok|Developer Mode/i);
    expect(text).not.toMatch(/YouTube|TikTok|Instagram|Vimeo|Twitch|Facebook|Dailymotion/i);
    expect(text).toContain("public video link");
  });
});
