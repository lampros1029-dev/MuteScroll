"use client";

import Link from "next/link";
import { useEffect, useState } from "react";

import { fetchMe, type Me } from "../../lib/api/account";
import { acceptTeamInvite, teamErrorMessage } from "../../lib/api/team";

import "./team-panel.css";

const INVALID_LINK_MESSAGE = "This invite link is not valid or has expired.";

/**
 * The page behind an invite link. A signed-out visitor is sent to sign in or sign up and comes back
 * here. A signed-in visitor confirms, and the API checks that the account has the invited address.
 */
export function TeamJoin({ token }: { readonly token: string | undefined }) {
  const [me, setMe] = useState<Me | null | undefined>(undefined);
  const [loadError, setLoadError] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<{ readonly code: string; readonly message: string } | null>(null);
  const [ownerEmail, setOwnerEmail] = useState<string | null>(null);
  const hasToken = token !== undefined && token !== "";

  useEffect(() => {
    if (!hasToken) return;
    const controller = new AbortController();
    void (async () => {
      try {
        const result = await fetchMe(controller.signal);
        if (controller.signal.aborted) return;
        if (result.ok) setMe(result.value);
        else setLoadError(result.error.message);
      } catch {
        // Aborted on unmount.
      }
    })();
    return () => controller.abort();
  }, [hasToken]);

  if (!hasToken) {
    return (
      <div className="team-join">
        <p className="field-error" role="alert">
          {INVALID_LINK_MESSAGE}
        </p>
        <p className="field-hint">Ask the team owner to send a new invite.</p>
      </div>
    );
  }
  if (loadError !== "") {
    return (
      <div className="team-join">
        <p className="field-error" role="alert">
          {loadError}
        </p>
      </div>
    );
  }
  if (me === undefined) {
    return (
      <div className="team-join">
        <p>Checking your account.</p>
      </div>
    );
  }

  const back = encodeURIComponent(`/team/join?token=${encodeURIComponent(token)}`);
  if (me === null) {
    return (
      <div className="team-join">
        <p>Sign in with the email address the invite was sent to. If you have no account yet, create one with that address.</p>
        <div className="team-actions">
          <Link className="btn btn-primary" href={`/login?next=${back}`}>
            Sign in
          </Link>
          <Link className="btn" href={`/signup?next=${back}`}>
            Create an account
          </Link>
        </div>
        <p className="field-hint">You come back to this page afterwards.</p>
      </div>
    );
  }

  if (ownerEmail !== null) {
    return (
      <div className="team-join">
        <p role="status">{ownerEmail === "" ? "You joined the team." : `You joined the team of ${ownerEmail}.`}</p>
        <p className="usage-meta">Your transcriptions now use the team&rsquo;s credits, and the team shares one transcript library.</p>
        <div className="team-actions">
          <Link className="btn btn-primary" href="/account">
            Go to your account
          </Link>
          <Link className="btn" href="/library">
            Transcript library
          </Link>
        </div>
      </div>
    );
  }

  async function join(): Promise<void> {
    if (token === undefined) return;
    setPending(true);
    setError(null);
    const result = await acceptTeamInvite(token);
    setPending(false);
    if (result.ok) setOwnerEmail(result.value);
    else setError({ code: result.error.code, message: teamErrorMessage(result.error) });
  }

  return (
    <div className="team-join">
      <p>
        You are signed in as <span className="team-email">{me.email}</span>.
      </p>
      <p className="usage-meta">Joining means your transcriptions use the team&rsquo;s credits and appear in the team&rsquo;s shared library.</p>
      {error === null ? null : (
        <p className="field-error" role="alert">
          {error.message}
        </p>
      )}
      {error?.code === "email_not_verified" ? (
        <p className="field-hint">
          Send the confirmation email from the <Link href="/account">account page</Link>, confirm, then open the invite link again.
        </p>
      ) : null}
      {error?.code === "forbidden" ? (
        <p className="field-hint">
          <Link href={`/login?next=${back}`}>Sign in with a different account</Link>
        </p>
      ) : null}
      <button className="btn btn-primary" type="button" disabled={pending} onClick={() => void join()}>
        {pending ? "Joining" : "Join the team"}
      </button>
      <p className="field-hint">This link works once.</p>
    </div>
  );
}
