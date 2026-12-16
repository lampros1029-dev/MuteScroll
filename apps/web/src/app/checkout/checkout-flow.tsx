"use client";

import { useCallback, useEffect, useState } from "react";

import { PromoCode } from "../../components/promo/promo-code";
import { UnlimitedNotice } from "../../components/promo/unlimited-notice";
import { fetchMe, type Me } from "../../lib/api/account";
import type { CheckoutTotals } from "./checkout-totals";
import { OrderSummary } from "./order-summary";
import { PaddleCheckout, closePaddleCheckout } from "./paddle-checkout";

type Account =
  | { readonly kind: "loading" }
  | { readonly kind: "signed_out" }
  | { readonly kind: "signed_in"; readonly me: Me }
  /** The account could not be read. Payment still works, and a promo code gets its own answer. */
  | { readonly kind: "unknown" };

export function CheckoutFlow({ transactionId }: { readonly transactionId: string }) {
  const [account, setAccount] = useState<Account>({ kind: "loading" });
  const [redeemed, setRedeemed] = useState(false);
  const [totals, setTotals] = useState<CheckoutTotals | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    void (async () => {
      try {
        const result = await fetchMe(controller.signal);
        if (controller.signal.aborted) return;
        if (!result.ok) setAccount({ kind: "unknown" });
        else if (result.value === null) setAccount({ kind: "signed_out" });
        else setAccount({ kind: "signed_in", me: result.value });
      } catch {
        if (!controller.signal.aborted) setAccount({ kind: "unknown" });
      }
    })();
    return () => controller.abort();
  }, []);

  const onUnlimited = useCallback(() => {
    closePaddleCheckout();
    setRedeemed(true);
  }, []);

  const me = account.kind === "signed_in" ? account.me : null;
  const unlimited = me?.unlimited === true;
  // An open payment stays payable: free use does not cover a Team plan, a seat or an existing subscription.
  if (redeemed || (unlimited && transactionId === "")) {
    return <UnlimitedNotice paidPlan={me !== null && me.plan.toLowerCase() !== "free"} announce={redeemed} />;
  }

  return (
    <>
      <p className="section-lede">
        {transactionId === ""
          ? "This page opens when you start a payment."
          : "The payment form uses the email on the signed-in account when there is one."}
      </p>
      {unlimited ? (
        <p className="usage-meta">
          Free unlimited use is on for this account, so you don&apos;t need to pay to transcribe. This payment is only
          needed for a Team plan, an extra seat, or a subscription you already have.
        </p>
      ) : null}
      {account.kind === "loading" ? null : (
        <PromoCode transactionId={transactionId} signedIn={account.kind !== "signed_out"} onUnlimited={onUnlimited} />
      )}
      {totals === null ? null : <OrderSummary totals={totals} />}
      {transactionId === "" ? null : (
        <PaddleCheckout
          transactionId={transactionId}
          email={account.kind === "loading" ? null : (me?.email ?? "")}
          onTotals={setTotals}
        />
      )}
    </>
  );
}
