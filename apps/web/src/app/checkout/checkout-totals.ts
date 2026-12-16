/** The figures Paddle.js sends with its checkout events, already in the currency's main unit (141.53, not 14153). */
export interface CheckoutTotals {
  readonly currency: string;
  readonly subtotal: number;
  readonly discount: number;
  readonly tax: number;
  /** Account credit Paddle holds for the customer and takes off this payment. */
  readonly credit: number;
  /** What is charged now: the total after credit. */
  readonly due: number;
}

/**
 * Reads the totals from any checkout event. Every event about an open checkout carries the same
 * `data`, so an address, tax number or discount change is picked up whichever event reports it.
 * Null means the event had no complete figures; nothing is filled in or worked out here.
 */
export function readCheckoutTotals(event: unknown): CheckoutTotals | null {
  const data = record(record(event)?.["data"]);
  const totals = record(data?.["totals"]);
  const currency = data?.["currency_code"];
  if (totals === null || typeof currency !== "string" || !/^[A-Z]{3}$/.test(currency)) return null;
  const subtotal = amount(totals["subtotal"]);
  const tax = amount(totals["tax"]);
  const total = amount(totals["total"]);
  if (subtotal === null || tax === null || total === null) return null;
  return {
    currency,
    subtotal,
    discount: amount(totals["discount"]) ?? 0,
    tax,
    credit: amount(totals["credit"]) ?? 0,
    due: amount(totals["balance"]) ?? total,
  };
}

export function formatAmount(value: number, currency: string): string {
  return new Intl.NumberFormat("en-US", { style: "currency", currency }).format(value);
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" ? (value as Record<string, unknown>) : null;
}

function amount(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}
