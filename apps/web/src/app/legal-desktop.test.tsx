// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import PrivacyPage from "./privacy/page";
import TermsPage from "./terms/page";

// connection() needs a live request; the pages only use it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));

afterEach(() => {
  vi.unstubAllEnvs();
});

const desktopHeading = () => document.getElementById("desktop");

describe("desktop sections of the legal pages", () => {
  it("say nothing about the app while it is hidden", async () => {
    for (const Page of [PrivacyPage, TermsPage]) {
      const { unmount } = render(await Page());
      expect(desktopHeading()).toBeNull();
      expect(document.body.textContent).not.toMatch(/Desktop/);
      unmount();
    }
  });

  it("show the privacy section to beta testers, and the terms only at launch", async () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    const privacy = render(await PrivacyPage());
    expect(desktopHeading()?.textContent).toBe("MuteScroll Desktop");
    privacy.unmount();
    render(await TermsPage());
    expect(desktopHeading()).toBeNull();
  });

  it("add section 13 and the changed wording to the public terms", async () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    render(await TermsPage());
    expect(screen.getByRole("heading", { level: 2, name: "13. MuteScroll Desktop" })).toBeTruthy();
    expect(document.body.textContent).toContain("together, “the web service”");
    expect(document.body.textContent).toContain("section 13 and the licence apply");
    expect(screen.getByRole("link", { name: "licence page" }).getAttribute("href")).toBe("/desktop/license");
  });
});
