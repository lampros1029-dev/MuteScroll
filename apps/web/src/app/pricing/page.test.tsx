// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import PricingPage from "./page";

describe("pricing page", () => {
  beforeEach(() => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("{}", { status: 401 })),
    );
  });

  it("says where a promo code goes, and links to checkout", () => {
    render(<PricingPage />);
    const line = screen.getByText(/Have a promo code\? Enter it at/);
    expect(line.querySelector("a")?.getAttribute("href")).toBe("/checkout");
  });

  it("gives the public founding code and never hints at a free-use one", () => {
    const { container } = render(<PricingPage />);
    const text = container.textContent ?? "";
    expect(text).toContain("typing MUTESCROLL100 on a Pro yearly checkout");
    expect(text).not.toMatch(/unlimited|free-use|free use code/i);
  });

  it("says audio files are taken on every plan", () => {
    render(<PricingPage />);
    expect(screen.getByText("Can I upload audio?")).toBeTruthy();
    expect(screen.getByRole("rowheader", { name: "Longest transcript of one recording" })).toBeTruthy();
  });

  it("says a longer recording is transcribed up to the limit, not refused", () => {
    const { container } = render(<PricingPage />);
    expect(screen.getByText("What if a recording is longer than my limit?")).toBeTruthy();
    expect(container.textContent).toContain("goes as far as the plan's length limit or your remaining credits");
    expect(container.textContent).not.toMatch(/Longest video/);
  });
});
