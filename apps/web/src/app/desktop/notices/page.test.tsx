// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DESKTOP_COMPONENTS } from "../../../lib/desktop-release";
import { INSTALLER_NOTICES } from "./notices-data";
import DesktopNoticesPage, { generateMetadata } from "./page";

// connection() needs a live request; the page only uses it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));

const NOT_FOUND = { digest: "NEXT_HTTP_ERROR_FALLBACK;404" };

// Built from the file path: under jsdom, `new URL(...)` is not a URL that fileURLToPath accepts.
const DESKTOP_DIR = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../../desktop");
const read = (file: string) => readFileSync(resolve(DESKTOP_DIR, file), "utf8").replace(/\r\n/g, "\n");

afterEach(() => {
  vi.unstubAllEnvs();
});

async function renderPage() {
  return render(await DesktopNoticesPage());
}

function section(title: RegExp): HTMLElement {
  const element = screen.getByRole("heading", { level: 2, name: title }).closest("section");
  if (element === null) throw new Error(`no section ${title}`);
  return element as HTMLElement;
}

/** STATIC_ENTRIES in the notices generator: the installer rows of THIRD_PARTY_NOTICES.txt. */
function generatorInstallerRows() {
  const source = read("scripts/release/third-party-notices.mjs");
  const list = /const STATIC_ENTRIES = \[([\s\S]*?)\n\];/.exec(source)?.[1];
  if (list === undefined) throw new Error("STATIC_ENTRIES not found in third-party-notices.mjs");
  return [...list.matchAll(/\{([\s\S]*?)\n {2}\}/g)].map(([, body = ""]) => {
    const text = (name: string) => new RegExp(`^\\s*${name}: "([^"]*)"`, "m").exec(body)?.[1] ?? null;
    return {
      name: text("name"),
      version: text("version"),
      license: /^\s*license: null/m.test(body) ? null : text("license"),
      url: text("repository"),
      note: text("note"),
    };
  });
}

describe("/desktop/notices visibility", () => {
  it("is a 404 while both flags are off", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "false");
    vi.stubEnv("DESKTOP_BETA", "");
    await expect(DesktopNoticesPage()).rejects.toMatchObject(NOT_FOUND);
  });

  it("renders for beta testers with the not-listed badge and noindex", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    expect(screen.getByText("Private beta · this page is not listed")).toBeTruthy();
    expect((await generateMetadata()).robots).toEqual({ index: false, follow: false });
  });

  it("renders publicly without the badge and may be indexed", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    await renderPage();
    expect(screen.queryByText(/Private beta/)).toBeNull();
    const metadata = await generateMetadata();
    expect(metadata.robots).toBeUndefined();
    expect(metadata.alternates?.canonical).toBe("/desktop/notices");
  });
});

describe("/desktop/notices content", () => {
  it("lists each runtime and model file with version, file, licence and pinned source", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const models = section(/^Runtime and models \(4\)$/);
    for (const component of DESKTOP_COMPONENTS) {
      const block = within(models).getByRole("heading", { level: 3, name: component.madeFrom }).closest("section");
      if (block === null) throw new Error(component.id);
      const text = block.textContent ?? "";
      for (const expected of [component.name, component.version, component.file, component.license, component.notice ?? ""]) {
        expect(text, component.id).toContain(expected);
      }
      const hrefs = within(block as HTMLElement)
        .getAllByRole("link")
        .map((link) => link.getAttribute("href"));
      expect(hrefs).toEqual([component.licenseUrl, ...component.urls]);
    }
  });

  it("uses the licence names components.toml gives, in its order", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const pinned = [...read("resources/components.toml").matchAll(/^license = "([^"]*)"$/gm)].map((match) => match[1]);
    const shown = [...section(/^Runtime and models/).querySelectorAll("dt")]
      .filter((dt) => dt.textContent === "Licence")
      .map((dt) => dt.nextElementSibling?.textContent?.split(" · ")[0]);
    expect(shown).toEqual(pinned);
  });

  it("lists the installer rows exactly as the THIRD_PARTY_NOTICES.txt generator does", async () => {
    expect(INSTALLER_NOTICES).toEqual(generatorInstallerRows());
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const installer = section(/^Installer and Windows components \(4\)$/);
    const items = within(installer).getAllByRole("listitem");
    expect(items).toHaveLength(INSTALLER_NOTICES.length);
    for (const [index, entry] of INSTALLER_NOTICES.entries()) {
      const text = items[index]?.textContent ?? "";
      expect(text).toContain(`Licence: ${entry.license ?? "vendor terms"}.`);
      if (entry.note !== null) expect(text).toContain(entry.note);
      expect(within(items[index] as HTMLElement).getByRole("link").getAttribute("href")).toBe(entry.url);
    }
  });

  it("points to the full per-package list in the install folder and links the licence", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    expect(section(/^Rust crates and JavaScript packages$/).textContent).toContain(
      "resources\\legal\\THIRD_PARTY_NOTICES.txt",
    );
    for (const link of screen.getAllByRole("link", { name: /licence/i })) {
      expect(link.getAttribute("href")).toBe("/desktop/license");
    }
  });

  it("keeps the copy rules", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    await renderPage();
    const text = document.body.textContent ?? "";
    expect(text).not.toMatch(/\bany\b/i);
    expect(text).not.toMatch(/[$€£]\s?\d|price|upgrade|trial|discount|checkout/i);
    expect(text).not.toMatch(/award|Grok|Developer Mode/i);
    expect(text).not.toMatch(/YouTube|TikTok|Instagram|Vimeo|Twitch|Facebook|Dailymotion/i);
  });
});
