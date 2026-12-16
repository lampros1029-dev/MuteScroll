// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CheckoutFlow } from "./checkout-flow";

const page = vi.hoisted(() => ({ opened: [] as string[], reloads: 0 }));

vi.mock("../../lib/api/account", async () => {
  const actual = await vi.importActual<typeof import("../../lib/api/account")>("../../lib/api/account");
  return {
    ...actual,
    openUrl: (url: string) => {
      page.opened.push(url);
    },
    reloadPage: () => {
      page.reloads += 1;
    },
  };
});

const script = vi.hoisted(() => ({ load: (): void => undefined }));

// The real script loads from Paddle's CDN; here window.Paddle is a stub that is already in place, unless a
// test removes it. Like next/script, this keeps the callbacks of the first render only.
vi.mock("next/script", async () => {
  const { useRef } = await vi.importActual<typeof import("react")>("react");
  return {
    default: function FakeScript(props: { readonly onLoad?: () => void; readonly onReady?: () => void }) {
      const first = useRef(props);
      script.load = () => {
        first.current.onLoad?.();
        first.current.onReady?.();
      };
      return null;
    },
  };
});

interface OpenOptions {
  readonly transactionId: string;
  readonly customer?: { readonly email: string };
  readonly settings: Record<string, unknown>;
}

const paddle = {
  initialized: [] as Array<{ checkout?: { settings: Record<string, unknown> } }>,
  opened: [] as OpenOptions[],
  closed: 0,
  emit: (_event: unknown): void => undefined,
};

function jsonResponse(status: number, body: unknown): Response {
  return { status, ok: status >= 200 && status < 300, text: async () => JSON.stringify(body) } as unknown as Response;
}

function account(extra: Record<string, unknown> = {}) {
  return {
    email: "reader@example.test",
    plan: "free",
    billing_interval: null,
    credits: { remaining: 20, allowance: 20, used: 0, bonus: 0, resets_at: "2027-01-01T00:00:00.000Z" },
    created_at: "2026-10-01T00:00:00.000Z",
    ...extra,
  };
}

/** Answers /me and replies to each promo request from the queue, keeping what was sent. */
function stubApi(me: Response, promoReplies: Response[] = []): Array<{ body: unknown; csrf: string | null }> {
  const sent: Array<{ body: unknown; csrf: string | null }> = [];
  document.cookie = "ms_csrf=csrf-test";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/v1/me") return me;
      if (url === "/api/v1/promo" && init?.method === "POST") {
        sent.push({ body: JSON.parse(String(init.body)), csrf: new Headers(init.headers).get("x-csrf-token") });
        return promoReplies.shift() ?? jsonResponse(500, {});
      }
      return jsonResponse(404, {});
    }),
  );
  return sent;
}

async function enter(code: string): Promise<HTMLInputElement> {
  const input = (await screen.findByLabelText("Promo code")) as HTMLInputElement;
  fireEvent.change(input, { target: { value: code } });
  fireEvent.click(screen.getByRole("button", { name: "Apply" }));
  return input;
}

const signedIn = () => jsonResponse(200, account());
const problem = (status: number, code: string, message: string) => jsonResponse(status, { error: { code, message } });

describe("CheckoutFlow", () => {
  beforeEach(() => {
    vi.stubEnv("NEXT_PUBLIC_PADDLE_CLIENT_TOKEN", "test_token");
    page.opened = [];
    page.reloads = 0;
    paddle.opened = [];
    paddle.closed = 0;
    window.Paddle = {
      Environment: { set: () => undefined },
      Initialize: (options: { eventCallback?: (event: { name?: string }) => void; checkout?: { settings: Record<string, unknown> } }) => {
        paddle.initialized.push(options);
        paddle.emit = (event) => options.eventCallback?.(event as { name?: string });
      },
      Checkout: {
        open: (options: OpenOptions) => {
          paddle.opened.push(options);
        },
        close: () => {
          paddle.closed += 1;
        },
      },
    } as unknown as NonNullable<Window["Paddle"]>;
  });

  afterEach(() => {
    sessionStorage.clear();
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  it("opens the payment form with the account email and without Paddle's own discount field", async () => {
    stubApi(signedIn());
    render(<CheckoutFlow transactionId="txn_open" />);
    await waitFor(() => expect(paddle.opened).toHaveLength(1));
    expect(paddle.opened[0]?.transactionId).toBe("txn_open");
    expect(paddle.opened[0]?.customer).toEqual({ email: "reader@example.test" });
    expect(paddle.opened[0]?.settings["showAddDiscounts"]).toBe(false);
    expect(paddle.initialized[0]?.checkout?.settings["showAddDiscounts"]).toBe(false);
  });

  it("opens the payment form once when Paddle's script arrives after the account", async () => {
    const stub = window.Paddle;
    delete window.Paddle;
    stubApi(signedIn());
    render(<CheckoutFlow transactionId="txn_slow_script" />);
    await screen.findByLabelText("Promo code");
    expect(paddle.opened).toEqual([]);
    if (stub !== undefined) window.Paddle = stub;
    act(() => script.load());
    expect(paddle.opened.map((options) => [options.transactionId, options.customer?.email])).toEqual([["txn_slow_script", "reader@example.test"]]);
  });

  it("shows the order summary only once Paddle sends figures, and follows later events", async () => {
    stubApi(signedIn());
    const view = render(<CheckoutFlow transactionId="txn_summary" />);
    await waitFor(() => expect(paddle.opened).toHaveLength(1));
    expect(screen.queryByText("Order summary")).toBeNull();

    const event = (name: string, totals: Record<string, number>) => ({ name, data: { currency_code: "USD", totals } });
    act(() => paddle.emit(event("checkout.loaded", { subtotal: 119, discount: 0, tax: 0, total: 119, credit: 0, balance: 119 })));
    expect(screen.getByRole("heading", { name: "Order summary" })).toBeTruthy();
    expect(screen.queryByText("Discount")).toBeNull();
    expect(screen.getByText("Total due today").nextElementSibling?.textContent).toBe("$119.00");

    act(() => paddle.emit(event("checkout.updated", { subtotal: 119, discount: 60, tax: 14.16, total: 73.16, credit: 0, balance: 73.16 })));
    expect(screen.getByText("Discount").nextElementSibling?.textContent).toBe("−$60.00");
    expect(screen.getByText("Tax").nextElementSibling?.textContent).toBe("$14.16");
    expect(screen.getByText("Total due today").nextElementSibling?.textContent).toBe("$73.16");

    act(() => paddle.emit({ name: "checkout.payment.initiated" }));
    expect(screen.getByText("Total due today")).toBeTruthy();
    view.unmount();
    expect(() => paddle.emit(event("checkout.updated", { subtotal: 1, discount: 0, tax: 0, total: 1 }))).not.toThrow();
  });

  it("has a labelled promo field that leaves the code as typed", async () => {
    stubApi(signedIn());
    render(<CheckoutFlow transactionId="" />);
    const input = await screen.findByLabelText("Promo code");
    expect(input.getAttribute("autocapitalize")).toBe("none");
    expect(input.getAttribute("spellcheck")).toBe("false");
    expect(screen.getByRole("status").textContent).toBe("");
    expect(document.querySelector(".paddle-checkout-frame")).toBeNull();
    expect(paddle.opened).toEqual([]);
  });

  it("gives a signed-out person a log-in link that comes back to this payment", async () => {
    stubApi(problem(401, "unauthorized", "Sign in required."));
    render(<CheckoutFlow transactionId="txn_out" />);
    const link = await screen.findByRole("link", { name: "Log in to use it" });
    expect(link.getAttribute("href")).toBe("/login?next=%2Fcheckout%3F_ptxn%3Dtxn_out");
    expect(screen.queryByLabelText("Promo code")).toBeNull();
    await waitFor(() => expect(paddle.opened).toHaveLength(1));
    expect(paddle.opened[0]?.customer).toBeUndefined();
  });

  it("replaces the payment form when the code turns on free unlimited use", async () => {
    const sent = stubApi(signedIn(), [jsonResponse(200, { kind: "unlimited" })]);
    render(<CheckoutFlow transactionId="txn_free" />);
    await waitFor(() => expect(paddle.opened).toHaveLength(1));
    await enter(" Plum/Kite+77 ");
    const heading = await screen.findByRole("heading", { name: "Free unlimited use is on for this account." });
    expect(sent).toEqual([{ body: { code: "Plum/Kite+77", transaction_id: "txn_free" }, csrf: "csrf-test" }]);
    expect(screen.getByText("You don't need to pay to transcribe.")).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(heading));
    expect(paddle.closed).toBe(1);
    expect(document.querySelector(".paddle-checkout-frame")).toBeNull();
    expect(screen.getByRole("link", { name: "Transcribe something" }).getAttribute("href")).toBe("/try");
    expect(screen.getByRole("link", { name: "Go to your account" }).getAttribute("href")).toBe("/account");
    expect(screen.queryByText(/also has a paid plan/)).toBeNull();
  });

  it("says an account with unlimited use needs no payment when none is open, and mentions a paid plan it still has", async () => {
    stubApi(jsonResponse(200, account({ unlimited: true, plan: "pro", billing_interval: "month" })));
    render(<CheckoutFlow transactionId="" />);
    expect(await screen.findByRole("heading", { name: "Free unlimited use is on for this account." })).toBeTruthy();
    expect(screen.getByText(/also has a paid plan/)).toBeTruthy();
    expect(screen.queryByLabelText("Promo code")).toBeNull();
  });

  it("still opens a payment an account with unlimited use started, such as a Team seat, with a note", async () => {
    stubApi(jsonResponse(200, account({ unlimited: true, plan: "team", billing_interval: "month" })));
    render(<CheckoutFlow transactionId="txn_seat" />);
    await waitFor(() => expect(paddle.opened.map((options) => options.transactionId)).toEqual(["txn_seat"]));
    expect(screen.getByText(/only needed for a Team plan, an extra seat, or a subscription/)).toBeTruthy();
    expect(screen.queryByRole("heading", { name: /Free unlimited use/ })).toBeNull();
  });

  it("reloads after a discount, then confirms it once on the reloaded page", async () => {
    stubApi(signedIn(), [jsonResponse(200, { kind: "discount_applied" })]);
    const view = render(<CheckoutFlow transactionId="txn_discount" />);
    await enter("MUTESCROLL100");
    await waitFor(() => expect(page.reloads).toBe(1));
    expect(screen.getByRole("status").textContent).toBe("Code applied. Loading the new total.");
    view.unmount();

    const reloaded = render(<CheckoutFlow transactionId="txn_discount" />);
    expect(await screen.findByText("Your promo code is applied to this payment.")).toBeTruthy();
    expect(screen.getByRole("status").textContent).toBe("Your promo code is applied to this payment.");
    reloaded.unmount();

    render(<CheckoutFlow transactionId="txn_discount" />);
    await screen.findByLabelText("Promo code");
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("goes to a new checkout when no payment was open", async () => {
    const sent = stubApi(signedIn(), [jsonResponse(200, { kind: "checkout", url: "https://checkout.example.test/pay" })]);
    render(<CheckoutFlow transactionId="" />);
    await enter("MUTESCROLL100");
    await waitFor(() => expect(page.opened).toEqual(["https://checkout.example.test/pay"]));
    expect(sent[0]?.body).toEqual({ code: "MUTESCROLL100" });
  });

  it("offers Pro yearly when the open payment is for something else", async () => {
    const sent = stubApi(signedIn(), [
      problem(409, "promo_not_applicable", "This code is for Pro, billed yearly."),
      jsonResponse(200, { kind: "checkout", url: "https://checkout.example.test/pro" }),
    ]);
    render(<CheckoutFlow transactionId="txn_creator" />);
    const input = await enter("MUTESCROLL100");
    expect((await screen.findByRole("alert")).textContent).toBe("This code is for Pro, billed yearly.");
    expect(input.value).toBe("MUTESCROLL100");
    fireEvent.click(screen.getByRole("button", { name: "Switch to Pro yearly" }));
    await waitFor(() => expect(page.opened).toEqual(["https://checkout.example.test/pro"]));
    expect(sent.map((request) => request.body)).toEqual([
      { code: "MUTESCROLL100", transaction_id: "txn_creator" },
      { code: "MUTESCROLL100" },
    ]);
  });

  it.each([
    [404, "promo_not_found", "That code isn't valid."],
    [409, "promo_used_up", "This code has reached its limit."],
    [409, "promo_payment_started", "This payment is already being processed or is finished, so a code can't be added to it."],
    [429, "rate_limited", "Too many attempts. Try again in 60 seconds."],
  ])("shows the %i %s message and keeps the code", async (status, code, message) => {
    stubApi(signedIn(), [problem(status, code, message)]);
    render(<CheckoutFlow transactionId="txn_err" />);
    const input = await enter("NOPE");
    expect((await screen.findByRole("alert")).textContent).toBe(message);
    expect(input.value).toBe("NOPE");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(screen.queryByRole("button", { name: "Switch to Pro yearly" })).toBeNull();
    fireEvent.change(input, { target: { value: "NOPE2" } });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("offers a log-in link when the session ended, and does not trust an unreadable answer", async () => {
    stubApi(signedIn(), [problem(401, "unauthorized", "Sign in required."), jsonResponse(200, { kind: "something_new" })]);
    render(<CheckoutFlow transactionId="" />);
    await enter("CODE");
    expect((await screen.findByRole("link", { name: "Log in" })).getAttribute("href")).toBe("/login?next=%2Fcheckout");
    await enter("CODE");
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("That did not work. Try again."));
    expect(page.opened).toEqual([]);
  });

  it("asks for a code before sending an empty one", async () => {
    const sent = stubApi(signedIn());
    render(<CheckoutFlow transactionId="" />);
    await enter("   ");
    expect((await screen.findByRole("alert")).textContent).toBe("Enter a code.");
    expect(sent).toEqual([]);
  });
});
