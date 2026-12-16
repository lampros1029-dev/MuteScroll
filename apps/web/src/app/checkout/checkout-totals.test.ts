import { describe, expect, it } from "vitest";

import { formatAmount, readCheckoutTotals } from "./checkout-totals";

const totals = { subtotal: 100, discount: 41, tax: 14.16, total: 73.16, credit: 0, balance: 73.16 };

describe("readCheckoutTotals", () => {
  it("reads the figures from any event about the open checkout", () => {
    for (const name of ["checkout.loaded", "checkout.updated", "checkout.customer.updated", "checkout.discount.removed"]) {
      expect(readCheckoutTotals({ name, data: { currency_code: "USD", totals } })).toEqual({
        currency: "USD",
        subtotal: 100,
        discount: 41,
        tax: 14.16,
        credit: 0,
        due: 73.16,
      });
    }
  });

  it("uses the balance after credit as the amount due, and the total when there is no balance", () => {
    const withCredit = { ...totals, credit: 10, balance: 63.16 };
    expect(readCheckoutTotals({ data: { currency_code: "EUR", totals: withCredit } })?.due).toBe(63.16);
    const { balance: _balance, ...noBalance } = totals;
    expect(readCheckoutTotals({ data: { currency_code: "EUR", totals: noBalance } })?.due).toBe(73.16);
  });

  it("returns null rather than filling in figures Paddle did not send", () => {
    const { tax: _tax, ...noTax } = totals;
    for (const event of [
      undefined,
      {},
      { name: "checkout.closed" },
      { data: { currency_code: "USD" } },
      { data: { totals } },
      { data: { currency_code: "usd!", totals } },
      { data: { currency_code: "USD", totals: noTax } },
      { data: { currency_code: "USD", totals: { ...totals, total: "73.16" } } },
    ]) {
      expect(readCheckoutTotals(event)).toBeNull();
    }
  });
});

describe("formatAmount", () => {
  it("uses the currency's own decimals", () => {
    expect(formatAmount(73.16, "USD")).toBe("$73.16");
    expect(formatAmount(59, "EUR")).toBe("€59.00");
    expect(formatAmount(1200, "JPY")).toBe("¥1,200");
  });
});
