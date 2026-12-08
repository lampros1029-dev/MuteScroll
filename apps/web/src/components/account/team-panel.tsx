"use client";

import { useEffect, useState, type FormEvent } from "react";

import {
  fetchTeam,
  inviteTeamMember,
  leaveTeam,
  removeTeamMember,
  revokeTeamInvite,
  teamErrorMessage,
  type OwnedTeam,
  type Team,
  type TeamMembership,
} from "../../lib/api/team";
import type { Result } from "../../lib/api/account";

import "./team-panel.css";

/**
 * The team section of the account page. A Team owner manages members and invites here. A member sees
 * whose team they are in and can leave. Every other account sees nothing.
 */
export function TeamPanel({ onLeft = reloadPage }: { readonly onLeft?: () => void } = {}) {
  const [team, setTeam] = useState<Team | null | undefined>(undefined);
  const [loadError, setLoadError] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [email, setEmail] = useState("");
  const [confirmLeave, setConfirmLeave] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    void (async () => {
      try {
        const result = await fetchTeam(controller.signal);
        if (controller.signal.aborted) return;
        if (result.ok) setTeam(result.value);
        else setLoadError(result.error.message);
      } catch {
        // Aborted on unmount.
      }
    })();
    return () => controller.abort();
  }, []);

  async function reload(): Promise<void> {
    try {
      const result = await fetchTeam();
      if (result.ok) setTeam(result.value);
    } catch {
      // The next action reloads again.
    }
  }

  async function run(action: () => Promise<Result<null>>, done: string): Promise<boolean> {
    setPending(true);
    setError("");
    setNotice("");
    const result = await action();
    if (result.ok) {
      setNotice(done);
      await reload();
    } else {
      setError(teamErrorMessage(result.error));
    }
    setPending(false);
    return result.ok;
  }

  async function invite(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const address = email.trim();
    if (address === "") return;
    if (await run(() => inviteTeamMember(address), `Invite sent to ${address}.`)) setEmail("");
  }

  /** The plan and credits on the rest of the page are the team's until it loads again. */
  async function leave(): Promise<void> {
    setPending(true);
    setError("");
    const result = await leaveTeam();
    setPending(false);
    if (!result.ok) {
      setError(teamErrorMessage(result.error));
      return;
    }
    setTeam(null);
    onLeft();
  }

  if (loadError !== "") {
    return (
      <section className="section" aria-labelledby="team-title">
        <h2 id="team-title" className="section-title-small">
          Team members
        </h2>
        <p className="field-error" role="alert">
          {loadError}
        </p>
      </section>
    );
  }
  if (team === undefined || team === null) return null;

  const messages = (
    <>
      {notice === "" ? null : (
        <p className="team-notice" role="status">
          {notice}
        </p>
      )}
      {error === "" ? null : (
        <p className="field-error" role="alert">
          {error}
        </p>
      )}
    </>
  );

  if (team.owned !== null) {
    return (
      <section className="section team-panel" aria-labelledby="team-title">
        <h2 id="team-title" className="section-title-small">
          Team members
        </h2>
        <OwnerView
          owned={team.owned}
          pending={pending}
          email={email}
          onEmail={setEmail}
          onInvite={(event) => void invite(event)}
          onRemove={(id, address) => void run(() => removeTeamMember(id), `${address} was removed from the team.`)}
          onRevoke={(id, address) => void run(() => revokeTeamInvite(id), `The invite to ${address} was revoked.`)}
        />
        {messages}
      </section>
    );
  }
  if (team.member_of === null) return null;

  return (
    <section className="section team-panel" aria-labelledby="team-title">
      <h2 id="team-title" className="section-title-small">
        Your team
      </h2>
      <MemberView membership={team.member_of} />
      {confirmLeave ? (
        <div className="team-confirm">
          <p>Leaving puts this account back on its own plan and credits. Your transcriptions stay in your library.</p>
          <div className="team-actions">
            <button className="btn btn-primary" type="button" disabled={pending} onClick={() => void leave()}>
              Leave the team
            </button>
            <button className="btn btn-quiet" type="button" disabled={pending} onClick={() => setConfirmLeave(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <button className="btn" type="button" onClick={() => setConfirmLeave(true)}>
          Leave team
        </button>
      )}
      {messages}
    </section>
  );
}

interface OwnerViewProps {
  readonly owned: OwnedTeam;
  readonly pending: boolean;
  readonly email: string;
  readonly onEmail: (value: string) => void;
  readonly onInvite: (event: FormEvent<HTMLFormElement>) => void;
  readonly onRemove: (id: string, email: string) => void;
  readonly onRevoke: (id: string, email: string) => void;
}

function OwnerView({ owned, pending, email, onEmail, onInvite, onRemove, onRevoke }: OwnerViewProps) {
  const { total, used } = owned.seats;
  const free = Math.max(0, total - used - owned.invites.length);
  const over = owned.members.filter((member) => member.status === "over_limit").length;
  // The API reports no seats once this account is off Team but still has people or invites to clear.
  const paused = total === 0;

  return (
    <>
      {paused ? (
        <p className="team-warning" role="status">
          This account is not on Team now, so the team is paused. Everyone listed here is on their own plan and credits. You can still
          remove members and revoke invites.
        </p>
      ) : (
        <>
          <p className="team-seats">
            {used} of {total} seats used
          </p>
          <p className="usage-meta">Everyone in the team uses this account&rsquo;s credits and shares one transcript library.</p>
        </>
      )}
      {over === 0 || paused ? null : (
        <p className="team-warning" role="status">
          The team has more members than seats. Anyone marked &ldquo;Over the seat limit&rdquo; is on their own plan and credits until you
          remove a member or add a seat.
        </p>
      )}

      <h3 className="team-subtitle">Members</h3>
      <ul className="team-list">
        <li className="team-row">
          <div className="team-who">
            <span className="team-email">You</span>
            <span className="team-detail">Owner</span>
          </div>
        </li>
        {owned.members.map((member) => (
          <li className="team-row" key={member.id}>
            <div className="team-who">
              <span className="team-email">{member.email}</span>
              <span className="team-detail">
                {paused ? "Paused" : member.status === "over_limit" ? "Over the seat limit" : member.joined_at === "" ? "Member" : `Joined ${formatDay(member.joined_at)}`}
              </span>
            </div>
            <button
              className="btn btn-small team-remove"
              type="button"
              disabled={pending}
              aria-label={`Remove ${member.email}`}
              onClick={() => onRemove(member.id, member.email)}
            >
              Remove
            </button>
          </li>
        ))}
      </ul>

      {owned.invites.length === 0 ? null : (
        <>
          <h3 className="team-subtitle">Pending invites</h3>
          <ul className="team-list">
            {owned.invites.map((invite) => (
              <li className="team-row" key={invite.id}>
                <div className="team-who">
                  <span className="team-email">{invite.email}</span>
                  <span className="team-detail">{invite.expires_at === "" ? "Not accepted yet" : `Expires ${formatDay(invite.expires_at)}`}</span>
                </div>
                <button
                  className="btn btn-small team-remove"
                  type="button"
                  disabled={pending}
                  aria-label={`Revoke the invite to ${invite.email}`}
                  onClick={() => onRevoke(invite.id, invite.email)}
                >
                  Revoke
                </button>
              </li>
            ))}
          </ul>
        </>
      )}

      <h3 className="team-subtitle">Invite a member</h3>
      {paused ? (
        <p className="usage-meta">Invites are sent from an account on the Team plan.</p>
      ) : free === 0 ? (
        <p className="usage-meta">Every seat is in use or has a pending invite. Remove a member, revoke an invite, or add a seat to invite someone.</p>
      ) : (
        <form className="team-invite" onSubmit={onInvite}>
          <label className="field-label" htmlFor="team-invite-email">
            Email address
          </label>
          <div className="paste-row">
            <input
              id="team-invite-email"
              className="field-input"
              type="email"
              name="email"
              autoComplete="off"
              spellCheck={false}
              required
              maxLength={254}
              value={email}
              onChange={(event) => onEmail(event.target.value)}
            />
            <button className="btn btn-primary" type="submit" disabled={pending}>
              {pending ? "Sending" : "Send invite"}
            </button>
          </div>
          <p className="field-hint">
            The link works once, for 7 days. The person signs in with this address to join. {free} {free === 1 ? "seat is" : "seats are"} free.
          </p>
        </form>
      )}
    </>
  );
}

function MemberView({ membership }: { readonly membership: TeamMembership }) {
  return (
    <>
      <p className="team-seats">
        You are in the team of <span className="team-email">{membership.owner_email}</span>
      </p>
      {membership.active ? (
        <p className="usage-meta">
          Your transcriptions use the team&rsquo;s credits, and the credits shown on this page are the team&rsquo;s. The team shares one transcript
          library.
        </p>
      ) : (
        <p className="team-warning" role="status">
          This team has no seat for you right now, so this account is on its own plan and credits. The team owner can change that.
        </p>
      )}
    </>
  );
}

function reloadPage(): void {
  window.location.reload();
}

function formatDay(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" }).format(date);
}
