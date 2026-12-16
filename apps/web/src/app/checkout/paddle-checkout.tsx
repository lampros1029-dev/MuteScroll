"use client";

import Script from "next/script";
import { useCallback, useEffect, useState } from "react";

import { trackUmami } from "../../lib/umami-track";
import { readCheckoutTotals, type CheckoutTotals } from "./checkout-totals";

const PADDLE_SRC = "https://cdn.paddle.com/paddle/v2/paddle.js";
const SUCCESS_URL = "https://mutescroll.xyz/billing/success";
const FRAME_TARGET = "paddle-checkout-frame";
const FRAME_STYLE = "width: 100%; min-width: 312px; background-color: #14130f; border: none;";

interface PaddleNamespace {
  Environment: {
    set: (environment: "sandbox" | "production") => void;
  };
  Initialize: (options: {
    readonly token: string;
    readonly eventCallback?: (event: { readonly name?: string }) => void;
    readonly checkout?: {
      readonly settings: {
        readonly displayMode: "inline";
        readonly theme: "dark";
        readonly variant: "one-page";
        readonly frameTarget: string;
        readonly frameInitialHeight: string;
        readonly frameStyle: string;
        readonly showAddDiscounts: boolean;
      };
    };
  }) => void;
  Checkout: {
    open: (options: {
      readonly transactionId: string;
      readonly customer?: { readonly email: string };
      readonly settings: {
        readonly displayMode: "inline";
        readonly theme: "dark";
        readonly variant: "one-page";
        readonly successUrl: string;
        readonly allowLogout: boolean;
        readonly frameTarget: string;
        readonly frameInitialHeight: string;
        readonly frameStyle: string;
        readonly showAddDiscounts: boolean;
      };
    }) => void;
    close: () => void;
  };
}

declare global {
  interface Window {
    Paddle?: PaddleNamespace;
  }
}

let paddleStarted = false;
let openedTransactionId = "";
let openedFrame: Element | null = null;
/** Paddle takes one event callback per page load, so it reports to whichever checkout is on screen. */
let totalsListener: ((totals: CheckoutTotals) => void) | null = null;

function checkoutEmail(value: string): string | undefined {
  const email = value.trim();
  if (email.length === 0 || email.length > 254 || !email.includes("@") || /\s/.test(email)) return undefined;
  return email;
}

function boot(transactionId: string, email: string): void {
  if (typeof window === "undefined") return;
  const paddle = window.Paddle;
  const token = process.env.NEXT_PUBLIC_PADDLE_CLIENT_TOKEN ?? "";
  const frame = document.querySelector(`.${FRAME_TARGET}`);
  if (!paddle || token.length === 0 || frame === null) return;

  if (!paddleStarted) {
    if (token.startsWith("test_")) paddle.Environment.set("sandbox");
    paddle.Initialize({
      token,
      eventCallback(event) {
        if (event.name === "checkout.completed") trackUmami("purchase");
        const totals = readCheckoutTotals(event);
        if (totals !== null) totalsListener?.(totals);
      },
      checkout: {
        settings: {
          displayMode: "inline",
          theme: "dark",
          variant: "one-page",
          frameTarget: FRAME_TARGET,
          frameInitialHeight: "450",
          frameStyle: FRAME_STYLE,
          showAddDiscounts: false,
        },
      },
    });
    paddleStarted = true;
  }

  const id = transactionId.trim();
  if (id.length === 0 || (openedTransactionId === id && openedFrame === frame)) return;
  const customerEmail = checkoutEmail(email);
  openedTransactionId = id;
  openedFrame = frame;
  paddle.Checkout.open({
    transactionId: id,
    ...(customerEmail === undefined ? {} : { customer: { email: customerEmail } }),
    settings: {
      displayMode: "inline",
      theme: "dark",
      variant: "one-page",
      successUrl: SUCCESS_URL,
      allowLogout: customerEmail === undefined,
      frameTarget: FRAME_TARGET,
      frameInitialHeight: "450",
      frameStyle: FRAME_STYLE,
      // The page has its own promo field.
      showAddDiscounts: false,
    },
  });
}

/** Takes the payment form off the page. Does nothing when none was opened. */
export function closePaddleCheckout(): void {
  if (openedTransactionId === "") return;
  openedTransactionId = "";
  openedFrame = null;
  window.Paddle?.Checkout.close();
}

interface PaddleCheckoutProps {
  readonly transactionId: string;
  /** Null while the account is still loading: the form waits for it. Empty when there is none. */
  readonly email: string | null;
  readonly onTotals: (totals: CheckoutTotals) => void;
}

export function PaddleCheckout({ transactionId, email, onTotals }: PaddleCheckoutProps) {
  const [scriptReady, setScriptReady] = useState(false);
  // next/script keeps the callbacks of the first render, so they may not read props. They only report
  // that Paddle is there, and the effect below opens the form with the current values.
  const onScript = useCallback(() => setScriptReady(true), []);

  useEffect(() => {
    totalsListener = onTotals;
    return () => {
      if (totalsListener === onTotals) totalsListener = null;
    };
  }, [onTotals]);

  useEffect(() => {
    if (email === null) return;
    boot(transactionId, email);
  }, [transactionId, email, scriptReady]);

  return (
    <>
      <div className={FRAME_TARGET} />
      {/* onLoad covers a mount while the script is still loading, onReady one after it has loaded. */}
      <Script src={PADDLE_SRC} strategy="afterInteractive" onLoad={onScript} onReady={onScript} />
    </>
  );
}
