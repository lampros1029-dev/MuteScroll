"use client";

import Link from "next/link";
import { useEffect, useId, useState, type FormEvent } from "react";

import { applyPromo, openUrl, reloadPage, type ApiErrorBody } from "../../lib/api/account";

const APPLIED_STORAGE_KEY = "ms_promo_applied";
const MAX_CODE_LENGTH = 64;

type PromoState =
  | { readonly kind: "idle" }
  | { readonly kind: "pending" }
  | { readonly kind: "status"; readonly message: string }
  | { readonly kind: "error"; readonly message: string; readonly action: "none" | "login" }
  /** The code is real but the open payment is for something else. `code` is the one that was sent. */
  | { readonly kind: "switch"; readonly message: string; readonly code: string };

interface PromoCodeProps {
  /** Empty when no payment is open. */
  readonly transactionId: string;
  readonly signedIn: boolean;
  readonly onUnlimited: () => void;
}

export function PromoCode({ transactionId, signedIn, onUnlimited }: PromoCodeProps) {
  const inputId = useId();
  const messageId = useId();
  const [code, setCode] = useState("");
  const [state, setState] = useState<PromoState>({ kind: "idle" });

  useEffect(() => {
    if (transactionId !== "" && takeApplied(transactionId)) {
      setState({ kind: "status", message: "Your promo code is applied to this payment." });
    }
  }, [transactionId]);

  const loginHref = `/login?next=${encodeURIComponent(
    transactionId === "" ? "/checkout" : `/checkout?_ptxn=${encodeURIComponent(transactionId)}`,
  )}`;

  if (!signedIn) {
    return (
      <p className="promo-login">
        Have a promo code?{" "}
        <Link className="promo-link" href={loginHref}>
          Log in to use it
        </Link>
      </p>
    );
  }

  async function send(value: string, transaction: string | undefined): Promise<void> {
    setState({ kind: "pending" });
    const result = await applyPromo(value, transaction);
    if (!result.ok) {
      setState(failure(result.error, value, transaction !== undefined));
      return;
    }
    switch (result.value.kind) {
      case "unlimited":
        onUnlimited();
        return;
      case "discount_applied":
        // The payment form reads its total once, when it opens, so it has to open again.
        rememberApplied(transactionId);
        setState({ kind: "status", message: "Code applied. Loading the new total." });
        reloadPage();
        return;
      case "checkout":
        setState({ kind: "status", message: "Code accepted. Opening checkout." });
        openUrl(result.value.url);
        return;
      default: {
        const unreachable: never = result.value;
        return unreachable;
      }
    }
  }

  function submit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (state.kind === "pending") return;
    const value = code.trim();
    if (value === "") {
      setState({ kind: "error", message: "Enter a code.", action: "none" });
      return;
    }
    if (value.length > MAX_CODE_LENGTH) {
      setState({ kind: "error", message: "That code isn't valid.", action: "none" });
      return;
    }
    void send(value, transactionId === "" ? undefined : transactionId);
  }

  const pending = state.kind === "pending";
  const problem = state.kind === "error" || state.kind === "switch" ? state.message : "";

  return (
    <form className="promo" onSubmit={submit} noValidate>
      <label className="field-label" htmlFor={inputId}>
        Promo code
      </label>
      <div className="promo-row">
        <input
          id={inputId}
          className="field-input"
          type="text"
          name="promo_code"
          value={code}
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          enterKeyHint="go"
          aria-invalid={problem !== ""}
          aria-describedby={messageId}
          onChange={(event) => {
            setCode(event.target.value);
            if (!pending) setState({ kind: "idle" });
          }}
        />
        {/* Not `disabled`: that would drop keyboard focus. A second submit while pending is ignored. */}
        <button className="btn promo-apply" type="submit" aria-disabled={pending}>
          {pending ? "Applying" : "Apply"}
        </button>
      </div>
      <div id={messageId}>
        <p className="promo-status" role="status">
          {state.kind === "status" ? state.message : ""}
        </p>
        {problem === "" ? null : (
          <p className="field-error" role="alert">
            {problem}
          </p>
        )}
      </div>
      {state.kind === "switch" ? (
        <button className="btn" type="button" onClick={() => void send(state.code, undefined)}>
          Switch to Pro yearly
        </button>
      ) : null}
      {state.kind === "error" && state.action === "login" ? (
        <Link className="btn" href={loginHref}>
          Log in
        </Link>
      ) : null}
    </form>
  );
}

function failure(error: ApiErrorBody, code: string, hadTransaction: boolean): PromoState {
  if (error.code === "promo_not_applicable" && hadTransaction) {
    return { kind: "switch", message: error.message, code };
  }
  return { kind: "error", message: error.message, action: error.status === 401 ? "login" : "none" };
}

/** Carries the confirmation across the reload. Without storage the discount line still shows it. */
function rememberApplied(transactionId: string): void {
  try {
    window.sessionStorage.setItem(APPLIED_STORAGE_KEY, transactionId);
  } catch {
    return;
  }
}

function takeApplied(transactionId: string): boolean {
  try {
    if (window.sessionStorage.getItem(APPLIED_STORAGE_KEY) !== transactionId) return false;
    window.sessionStorage.removeItem(APPLIED_STORAGE_KEY);
    return true;
  } catch {
    return false;
  }
}
