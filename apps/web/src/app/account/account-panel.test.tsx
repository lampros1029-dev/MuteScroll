// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AccountPanel } from "./account-panel";

const opened = vi.hoisted(() => ({ urls: [] as string[] }));

vi.mock("../../lib/api/account", async () => {
  const actual = await vi.importActual<typeof import("../../lib/api/account")>("../../lib/api/account");
  return {
    ...actual,
    openUrl: (url: string) => {
      opened.urls.push(url);
    },
  };
});

function jsonResponse(status: number, body: unknown): Response {
  return {
    status,
    ok: status >= 200 && status < 300,
    text: async () => JSON.stringify(body),
    json: async () => body,
  } as unknown as Response;
}

function account(plan: string, interval: "month" | "year" | null) {
  return {
    email: "reader@example.test",
    plan,
    billing_interval: interval,
    credits: { remaining: 400, allowance: 400, used: 0, bonus: 0, resets_at: "2026-11-01T00:00:00.000Z" },
    seats: { included: plan === "team" ? 3 : 1, extra: 0 },
    created_at: "2026-10-01T00:00:00.000Z",
  };
}

function stubAccount(plan: string, interval: "month" | "year" | null, checkoutBodies: unknown[]) {
  document.cookie = "ms_csrf=csrf-test";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/v1/me") return jsonResponse(200, account(plan, interval));
      if (url === "/api/v1/api-keys") return jsonResponse(200, { items: [] });
      if (url === "/api/v1/oauth/grants") return jsonResponse(200, { grants: [] });
      if (url === "/api/v1/checkout" && init?.method === "POST") {
        checkoutBodies.push(JSON.parse(String(init.body)));
        return jsonResponse(200, { url: "https://checkout.example.test/pay" });
      }
      return jsonResponse(404, {});
    }),
  );
}

describe("AccountPanel billing interval", () => {
  afterEach(() => {
    opened.urls = [];
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("offers the next plan monthly when the subscription is monthly", async () => {
    const checkoutBodies: unknown[] = [];
    stubAccount("creator", "month", checkoutBodies);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Creator" })).toBeTruthy();
    expect(screen.getByText("reader@example.test")).toBeTruthy();
    expect(screen.getByText("0 of 400 credits used")).toBeTruthy();
    expect(screen.getByText("400 credits remaining.")).toBeTruthy();
    expect(screen.getByText("Resets Nov 1, 2026.")).toBeTruthy();
    expect(screen.getAllByText("$7.99").length).toBeGreaterThan(0);
    expect(screen.getByRole("heading", { name: "Pro" })).toBeTruthy();
    expect(screen.getByText("For daily research, hooks and scripts.")).toBeTruthy();
    expect(screen.getAllByText("$16.99").length).toBeGreaterThan(0);
    expect(document.body.textContent ?? "").not.toMatch(/\$119|per year/);
    fireEvent.click(screen.getByRole("button", { name: "Continue to Pro" }));
    await waitFor(() => expect(checkoutBodies).toEqual([{ plan: "pro", interval: "month" }]));
  });

  it("keeps a yearly subscriber on yearly prices", async () => {
    const checkoutBodies: unknown[] = [];
    stubAccount("creator", "year", checkoutBodies);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Pro" })).toBeTruthy();
    expect(screen.getAllByText("$59").length).toBeGreaterThan(0);
    expect(screen.getAllByText("$119").length).toBeGreaterThan(0);
    expect(document.body.textContent ?? "").toMatch(/per year/);
    fireEvent.click(screen.getByRole("button", { name: "Continue to Pro" }));
    await waitFor(() => expect(checkoutBodies).toEqual([{ plan: "pro", interval: "year" }]));
  });

  it("does not invent a yearly offer when the interval is missing", async () => {
    const checkoutBodies: unknown[] = [];
    stubAccount("creator", null, checkoutBodies);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Creator" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Continue to Pro" })).toBeNull();
    expect(document.body.textContent ?? "").not.toMatch(/\$119|per year|per month/);
    expect(checkoutBodies).toEqual([]);
  });

  it("offers Team at the Pro interval and stops at Team", async () => {
    const proBodies: unknown[] = [];
    stubAccount("pro", "month", proBodies);
    const { unmount } = render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Team / API" })).toBeTruthy();
    expect(screen.getAllByText("$49").length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole("button", { name: "Continue to Team / API" }));
    await waitFor(() => expect(proBodies).toEqual([{ plan: "team", interval: "month" }]));
    unmount();

    const teamBodies: unknown[] = [];
    stubAccount("team", "month", teamBodies);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Team" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Continue to/ })).toBeNull();
    expect(screen.getByRole("heading", { name: "Extra seat" })).toBeTruthy();
    expect(screen.getByText(/\$12 per month/)).toBeTruthy();
  });
});

describe("AccountPanel unlimited use", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function stubUnlimited(plan: string, interval: "month" | "year" | null) {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/v1/me") return jsonResponse(200, { ...account(plan, interval), unlimited: true });
        if (url === "/api/v1/api-keys") return jsonResponse(200, { items: [] });
        if (url === "/api/v1/oauth/grants") return jsonResponse(200, { grants: [] });
        return jsonResponse(404, {});
      }),
    );
  }

  it("shows Unlimited in place of the credits bar, with nothing to buy", async () => {
    stubUnlimited("free", null);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Unlimited" })).toBeTruthy();
    expect(screen.queryByRole("meter")).toBeNull();
    expect(screen.queryByText(/credits remaining|credits used/)).toBeNull();
    expect(screen.queryByRole("heading", { name: "Credit packs" })).toBeNull();
    expect(screen.queryByRole("button", { name: /Continue to|Add credits|Manage subscription/ })).toBeNull();
  });

  it("drops the next-plan offer for a paid plan and keeps the way to cancel it", async () => {
    stubUnlimited("creator", "month");
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Unlimited" })).toBeTruthy();
    expect(screen.getByText(/also has the Creator plan/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Manage subscription" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Continue to/ })).toBeNull();
  });

  it("keeps the credits bar when the API does not send the field", async () => {
    stubAccount("free", null, []);
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Free" })).toBeTruthy();
    expect(screen.getByRole("meter")).toBeTruthy();
  });
});

describe("AccountPanel email verification", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  function stubVerification(emailVerified: boolean, verification: Response) {
    document.cookie = "ms_csrf=csrf-test";
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/v1/me") return jsonResponse(200, { ...account("free", null), email_verified: emailVerified });
        if (url === "/api/v1/api-keys") return jsonResponse(200, { items: [] });
        if (url === "/api/v1/oauth/grants") return jsonResponse(200, { grants: [] });
        if (url === "/api/v1/auth/email/verification") return verification;
        return jsonResponse(404, {});
      }),
    );
  }

  it("opens the Paddle portal from Manage subscription on a paid plan, and hides it on Free", async () => {
    document.cookie = "ms_csrf=csrf-test";
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/v1/me") return jsonResponse(200, account("creator", "month"));
        if (url === "/api/v1/api-keys") return jsonResponse(200, { items: [] });
        if (url === "/api/v1/oauth/grants") return jsonResponse(200, { grants: [] });
        if (url === "/api/v1/billing/portal" && init?.method === "POST") {
          calls.push(String(new Headers(init.headers).get("x-csrf-token")));
          return jsonResponse(200, { url: "https://portal.example.test/manage" });
        }
        return jsonResponse(404, {});
      }),
    );
    const view = render(<AccountPanel />);
    fireEvent.click(await screen.findByRole("button", { name: "Manage subscription" }));
    await waitFor(() => expect(opened.urls).toEqual(["https://portal.example.test/manage"]));
    expect(calls).toEqual(["csrf-test"]);
    view.unmount();

    stubAccount("free", null, []);
    render(<AccountPanel />);
    await screen.findByText("reader@example.test");
    expect(screen.queryByRole("button", { name: "Manage subscription" })).toBeNull();
  });

  it("shows an active team member as a Team member with the team's credits and no packs to buy", async () => {
    document.cookie = "ms_csrf=csrf-test";
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/v1/me") {
          return jsonResponse(200, {
            ...account("free", null),
            credits: { remaining: 5990, allowance: 6000, used: 10, bonus: 0, resets_at: "2026-11-01T00:00:00.000Z" },
            team: { role: "member", owned: null, member_of: { owner_email: "owner@example.test", joined_at: "2026-10-20T00:00:00.000Z", active: true } },
          });
        }
        if (url === "/api/v1/api-keys") return jsonResponse(200, { items: [] });
        if (url === "/api/v1/oauth/grants") return jsonResponse(200, { grants: [] });
        return jsonResponse(404, {});
      }),
    );
    render(<AccountPanel />);
    expect(await screen.findByRole("heading", { name: "Team member" })).toBeTruthy();
    expect(screen.getByText(/You are in the team of owner@example.test/)).toBeTruthy();
    expect(screen.getByText("Your credits come from your team. The team owner adds credit packs.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add credits" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "Free" })).toBeNull();
  });

  it("requests a verification email with the CSRF header", async () => {
    stubVerification(false, jsonResponse(202, { status: "accepted" }));
    render(<AccountPanel />);
    expect(await screen.findByText("This email is not confirmed yet.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Send verification email" }));
    expect((await screen.findByRole("status")).textContent).toBe("Check your inbox.");
    const fetchMock = vi.mocked(fetch);
    const verification = fetchMock.mock.calls.find((call) => call[0] === "/api/v1/auth/email/verification");
    expect(verification).toBeTruthy();
    const init = verification?.[1] as RequestInit;
    expect(init.method).toBe("POST");
    expect(init.headers).toMatchObject({ "x-csrf-token": "csrf-test" });
    expect(init.body).toBeUndefined();
  });

  it("does not say to check the inbox when mail is not configured", async () => {
    stubVerification(false, jsonResponse(503, { error: { code: "email_not_configured", message: "Email is not configured." } }));
    render(<AccountPanel />);
    fireEvent.click(await screen.findByRole("button", { name: "Send verification email" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Mail could not be sent.");
    expect(screen.queryByText("Check your inbox.")).toBeNull();
    expect(document.body.textContent ?? "").not.toContain("Email is not configured.");
  });

  it("shows a confirmed address without a send button", async () => {
    stubVerification(true, jsonResponse(500, {}));
    render(<AccountPanel />);
    expect(await screen.findByText("This email is confirmed.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send verification email" })).toBeNull();
  });
});
