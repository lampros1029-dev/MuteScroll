// @vitest-environment jsdom
import { render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import PrivacyPage from "./page";

// connection() needs a live request; the page only uses it to make the flags request-time values.
vi.mock("next/server", () => ({ connection: async () => undefined }));

afterEach(() => {
  vi.unstubAllEnvs();
});

const desktopHeading = () => document.getElementById("desktop");

describe("desktop note on the privacy page", () => {
  it("says nothing about the app while it is hidden", async () => {
    render(await PrivacyPage());
    expect(desktopHeading()).toBeNull();
    expect(document.body.textContent).not.toMatch(/Desktop/);
  });

  it.each(["DESKTOP_BETA", "DESKTOP_PUBLIC"])("shows the privacy note once %s is on", async (flag) => {
    vi.stubEnv(flag, "true");
    render(await PrivacyPage());
    expect(desktopHeading()?.textContent).toBe("MuteScroll Desktop");
    expect(document.body.textContent).toContain("sees your IP address");
  });
});
