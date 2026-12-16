"use client";

import Link from "next/link";
import { useEffect, useRef } from "react";

/** Stands in for the payment form once free unlimited use is on and no payment is open. */
export function UnlimitedNotice({ paidPlan, announce }: { readonly paidPlan: boolean; readonly announce: boolean }) {
  const heading = useRef<HTMLHeadingElement>(null);

  // The form that had focus is gone after a code is redeemed, so focus moves to what replaced it.
  useEffect(() => {
    if (announce) heading.current?.focus();
  }, [announce]);

  return (
    <section className="usage-card promo-done" aria-labelledby="unlimited-title">
      <h2 id="unlimited-title" className="section-title-small" ref={heading} tabIndex={-1}>
        Free unlimited use is on for this account.
      </h2>
      <p>You don&apos;t need to pay to transcribe.</p>
      {paidPlan ? (
        <p className="usage-meta">This account also has a paid plan. You can cancel it on your account page.</p>
      ) : null}
      <div className="promo-actions">
        <Link className="btn btn-primary" href="/try">
          Transcribe something
        </Link>
        <Link className="btn" href="/account">
          Go to your account
        </Link>
      </div>
    </section>
  );
}
