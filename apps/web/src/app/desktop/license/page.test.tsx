// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { EULA_EL, EULA_EN } from "./eula-text";
import { LegalMarkdown, parseLegalMarkdown } from "./legal-markdown";
import { LICENSE_COPY } from "./license-view";
import DesktopLicensePage, { generateMetadata } from "./page";

// connection() needs a live request; the page only uses it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));

const NOT_FOUND = { digest: "NEXT_HTTP_ERROR_FALLBACK;404" };

// Built from the file path: under jsdom, `new URL(...)` is not a URL that fileURLToPath accepts.
const LEGAL_DIR = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../desktop/resources/legal");

afterEach(() => {
  vi.unstubAllEnvs();
});

function props(query: Record<string, string> = {}) {
  return { searchParams: Promise.resolve(query) };
}

async function renderPage(query: Record<string, string> = {}) {
  return render(await DesktopLicensePage(props(query)));
}

function article(): HTMLElement {
  const element = document.querySelector("article");
  if (element === null) throw new Error("no article");
  return element as HTMLElement;
}

/** Block texts in document order, one space apart: what a reader sees, without the markup. */
function renderedText(root: HTMLElement): string {
  return [...root.querySelectorAll("h2, h3, p, li")]
    .map((element) => element.textContent ?? "")
    .join(" ")
    .replace(/\s+/g, " ")
    .trim();
}

/** The source with its Markdown markers removed. */
function sourceText(markdown: string): string {
  return markdown
    .split("\n")
    .map((line) => line.replace(/^#{1,2}\s+/, "").replace(/^>\s?/, "").replace(/^\s*-\s+/, ""))
    .join(" ")
    .replace(/\*\*\*|\*\*|`/g, "")
    .replace(/<(https:\/\/[^>\s]+)>/g, "$1")
    .replace(/\[([^\]]+)\]\([^)\s]+\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
}

describe("/desktop/license visibility", () => {
  it("is a 404 while both flags are off", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "false");
    vi.stubEnv("DESKTOP_BETA", "");
    await expect(DesktopLicensePage(props())).rejects.toMatchObject(NOT_FOUND);
  });

  it("renders for beta testers with the not-listed badge and noindex", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    expect(screen.getByText("Private beta · this page is not listed")).toBeTruthy();
    const metadata = await generateMetadata(props());
    expect(metadata.robots).toEqual({ index: false, follow: false });
  });

  it("renders publicly without the badge and may be indexed", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    await renderPage();
    expect(screen.queryByText(/Private beta/)).toBeNull();
    const metadata = await generateMetadata(props());
    expect(metadata.robots).toBeUndefined();
    expect(metadata.alternates?.canonical).toBe("/desktop/license");
    expect(metadata.alternates?.languages).toEqual({ en: "/desktop/license", el: "/desktop/license?lang=el" });
  });
});

describe("/desktop/license text", () => {
  it("is the same EULA the app and the installer bundle (run apps/web/scripts/sync-desktop-legal.mjs if not)", () => {
    const read = (file: string) => readFileSync(resolve(LEGAL_DIR, file), "utf8").replace(/\r\n/g, "\n");
    expect(EULA_EN).toBe(read("eula.en.md"));
    expect(EULA_EL).toBe(read("eula.el.md"));
  });

  it("shows the English text by default, every word of it", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    expect(screen.getByRole("heading", { level: 1, name: LICENSE_COPY.en.title })).toBeTruthy();
    expect(renderedText(article())).toBe(sourceText(EULA_EN));
    const paragraphs = [...article().querySelectorAll("p")].map((p) => p.textContent);
    expect(paragraphs[0]).toBe("Required Notice: Copyright (c) 2026 MuteScroll (https://mutescroll.xyz)");
    expect(screen.getByRole("heading", { level: 2, name: "PolyForm Noncommercial License 1.0.0" })).toBeTruthy();
    expect(screen.getByRole("heading", { level: 3, name: "No Liability" })).toBeTruthy();
    expect(screen.getByText("Trademark notice").className).toBe("desktop-legal-title");
  });

  it("shows the Greek text with ?lang=el and marks the official English part", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage({ lang: "el" });
    expect(screen.getByRole("heading", { level: 1, name: LICENSE_COPY.el.title })).toBeTruthy();
    expect(renderedText(article())).toBe(sourceText(EULA_EL));
    expect(screen.getByText("Σύνοψη").className).toBe("desktop-legal-title");
    expect(article().querySelectorAll("ul > li").length).toBeGreaterThanOrEqual(3);
    const official = screen.getByRole("heading", { level: 2, name: "PolyForm Noncommercial License 1.0.0" });
    expect(official.closest("[lang]")?.getAttribute("lang")).toBe("en");
    expect(screen.getByText(/^Μπορείς να χρησιμοποιείς/).closest("[lang]")?.getAttribute("lang")).toBe("el");
    expect(screen.getByRole("link", { name: "Ελληνικά" }).getAttribute("aria-current")).toBe("page");
    const metadata = await generateMetadata(props({ lang: "el" }));
    expect(metadata.alternates?.canonical).toBe("/desktop/license?lang=el");
    expect(metadata.title).toBe(LICENSE_COPY.el.title);
  });

  it("falls back to English for an unknown language", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage({ lang: "xx" });
    expect(renderedText(article())).toBe(sourceText(EULA_EN));
  });

  it("keeps the in-page links working", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const internal = [...article().querySelectorAll('a[href^="#"]')];
    expect(internal.length).toBeGreaterThanOrEqual(3);
    for (const anchor of internal) {
      const id = anchor.getAttribute("href")?.slice(1) ?? "";
      expect(document.getElementById(id), `#${id}`).not.toBeNull();
    }
    const polyform = screen.getAllByRole("link", { name: "https://polyformproject.org/licenses/noncommercial/1.0.0" });
    expect(polyform[0]?.getAttribute("href")).toBe("https://polyformproject.org/licenses/noncommercial/1.0.0");
    expect(screen.getByRole("link", { name: "third-party notices" }).getAttribute("href")).toBe("/desktop/notices");
  });
});

describe("legal markdown renderer", () => {
  it("renders markup as text and links only anchors and https", () => {
    const blocks = parseLegalMarkdown(
      "# Title\n\n<script>alert(1)</script> [x](javascript:alert(1)) [y](http://example.test) [z](#title) <img src=x onerror=alert(1)>",
    );
    render(
      <div data-testid="out">
        <LegalMarkdown blocks={blocks} />
      </div>,
    );
    const out = screen.getByTestId("out");
    expect(out.querySelector("script, img")).toBeNull();
    expect([...out.querySelectorAll("a")].map((a) => a.getAttribute("href"))).toEqual(["#title"]);
    expect(out.textContent).toContain("<script>alert(1)</script>");
  });

  it("gives headings GitHub-style ids", () => {
    const [heading] = parseLegalMarkdown("## Changes and New Works License");
    expect(heading).toEqual({
      kind: "heading",
      level: 2,
      text: "Changes and New Works License",
      id: "changes-and-new-works-license",
    });
  });
});

describe("/desktop/license copy rules", () => {
  // The EULA is legal text and says "any" throughout; the rules here cover the page around it.
  it("adds no price, platform name or award claim", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    for (const lang of ["en", "el"]) {
      const { unmount } = await renderPage({ lang });
      const text = document.body.textContent ?? "";
      expect(text).not.toMatch(/[$€£]\s?\d|price|upgrade|trial|discount|checkout/i);
      expect(text).not.toMatch(/award|Grok|Developer Mode/i);
      expect(text).not.toMatch(/YouTube|TikTok|Instagram|Vimeo|Twitch|Facebook|Dailymotion/i);
      unmount();
    }
    const chrome = JSON.stringify(LICENSE_COPY);
    expect(chrome).not.toMatch(/\bany\b/i);
    expect(chrome).toMatch(/non-commercial/);
  });
});
