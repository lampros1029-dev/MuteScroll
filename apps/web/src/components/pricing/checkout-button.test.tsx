// @vitest-environment jsdom
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CheckoutButton } from "./checkout-button";

describe("CheckoutButton", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("shows the sold-out message for the Founding Pass as the API sends it", async () => {
    const message = "All 100 Founding Passes are taken. Pro billed yearly is still available.";
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({ status: 409, ok: false, text: async () => JSON.stringify({ error: { code: "promo_used_up", message } }) })),
    );
    render(<CheckoutButton plan="founding" interval="year" className="btn" signedIn />);
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect((await screen.findByRole("alert")).textContent).toBe(message);
  });
});
