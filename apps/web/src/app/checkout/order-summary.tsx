"use client";

import { formatAmount, type CheckoutTotals } from "./checkout-totals";

/** The inline payment form shows no total of its own, so Paddle's figures are listed here. */
export function OrderSummary({ totals }: { readonly totals: CheckoutTotals }) {
  const money = (value: number) => formatAmount(value, totals.currency);
  return (
    <section className="order-summary" aria-labelledby="order-summary-title">
      <h2 id="order-summary-title" className="order-summary-title">
        Order summary
      </h2>
      <dl>
        <div>
          <dt>Subtotal</dt>
          <dd>{money(totals.subtotal)}</dd>
        </div>
        {totals.discount > 0 ? (
          <div className="order-discount">
            <dt>Discount</dt>
            <dd>&minus;{money(totals.discount)}</dd>
          </div>
        ) : null}
        <div>
          <dt>Tax</dt>
          <dd>{money(totals.tax)}</dd>
        </div>
        {totals.credit > 0 ? (
          <div>
            <dt>Account credit</dt>
            <dd>&minus;{money(totals.credit)}</dd>
          </div>
        ) : null}
        <div className="order-total">
          <dt>Total due today</dt>
          <dd>{money(totals.due)}</dd>
        </div>
      </dl>
    </section>
  );
}
