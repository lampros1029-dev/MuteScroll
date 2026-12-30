// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { PHASE_PRODUCTION_SERVER } from "next/constants";
import { describe, expect, it } from "vitest";

import nextConfig from "../../../next.config";

import PlansPage from "./page";

describe("plans page", () => {
  it("states the anonymous allowance and does not sell", () => {
    render(<PlansPage />);
    expect(screen.getByRole("heading", { level: 1, name: "Limits" })).toBeTruthy();
    expect(screen.getByText(/5 credits per rolling 7 days/)).toBeTruthy();
    expect(screen.getByText(/One credit covers up to 10 minutes of audio/)).toBeTruthy();
    expect(screen.getByText("Paid plans are described on the website.")).toBeTruthy();

    expect(screen.getByText(/public video link, or an audio or video file you upload/)).toBeTruthy();
    expect(screen.getByText(/Audio: MP3, M4A, WAV, OGG, OPUS, FLAC, AAC, AMR/)).toBeTruthy();

    expect(screen.getByText(/A longer recording is not refused/)).toBeTruthy();

    expect(screen.queryAllByRole("link")).toHaveLength(0);
    expect(screen.queryByRole("button")).toBeNull();

    const text = document.body.textContent ?? "";
    expect(text).not.toMatch(/\$|save|Founding Pass|checkout|upgrade|promo|discount|pricing/i);
  });
});

describe("/plans route", () => {
  it("does not redirect to the pricing page", async () => {
    const config = nextConfig(PHASE_PRODUCTION_SERVER);
    const redirects = config.redirects === undefined ? [] : await config.redirects();
    expect(redirects.some((rule) => rule.source === "/plans")).toBe(false);
  });
});
