import { csrfHeaders } from "../csrf";
import type { ApiErrorBody, Result } from "./account";

/** One person in the team other than its owner. `id` is the row handle used to remove them. */
export interface TeamMember {
  readonly id: string;
  readonly email: string;
  readonly joined_at: string;
  readonly status: "active" | "over_limit";
}

export interface TeamInvite {
  readonly id: string;
  readonly email: string;
  readonly expires_at: string;
}

export interface OwnedTeam {
  readonly seats: { readonly total: number; readonly used: number };
  readonly members: readonly TeamMember[];
  readonly invites: readonly TeamInvite[];
}

export interface TeamMembership {
  readonly owner_email: string;
  readonly joined_at: string;
  /** False while the team's owner is not on Team, or the team has more members than seats. */
  readonly active: boolean;
}

/** The `team` block of GET /v1/team. Null for an account that neither holds Team nor is a member. */
export interface Team {
  readonly owned: OwnedTeam | null;
  readonly member_of: TeamMembership | null;
}

const CONNECTION_ERROR: ApiErrorBody = { status: 0, code: "network_error", message: "The connection failed. Try again." };
const UNREADABLE = "The team could not be loaded.";

/** 401 reads as "no team to show": the account page already tells a signed-out visitor to sign in. */
export async function fetchTeam(signal?: AbortSignal): Promise<Result<Team | null>> {
  try {
    const response = await fetch("/api/v1/team", { method: "GET", headers: { accept: "application/json" }, cache: "no-store", signal });
    const body = await parseJson(response);
    // 404 is an API that does not have teams yet: nothing to show, not an error.
    if (response.status === 401 || response.status === 404) return { ok: true, value: null };
    if (!response.ok) return { ok: false, error: errorFrom(response.status, body) };
    const team = parseTeamBody(body);
    if (team === undefined) return { ok: false, error: { status: response.status, code: "invalid_response", message: UNREADABLE } };
    return { ok: true, value: team };
  } catch (error) {
    if (isAbort(error)) throw error;
    return { ok: false, error: CONNECTION_ERROR };
  }
}

export async function inviteTeamMember(email: string): Promise<Result<null>> {
  const sent = await send("POST", "/api/v1/team/invites", { email });
  return sent.ok ? { ok: true, value: null } : sent;
}

export async function revokeTeamInvite(id: string): Promise<Result<null>> {
  const sent = await send("DELETE", `/api/v1/team/invites/${encodeURIComponent(id)}`);
  return sent.ok ? { ok: true, value: null } : sent;
}

export async function removeTeamMember(id: string): Promise<Result<null>> {
  const sent = await send("DELETE", `/api/v1/team/members/${encodeURIComponent(id)}`);
  return sent.ok ? { ok: true, value: null } : sent;
}

export async function leaveTeam(): Promise<Result<null>> {
  const sent = await send("POST", "/api/v1/team/leave");
  return sent.ok ? { ok: true, value: null } : sent;
}

/** Accepts an invite as the signed-in account. The value is the team owner's email. */
export async function acceptTeamInvite(token: string): Promise<Result<string>> {
  const sent = await send("POST", "/api/v1/team/accept", { token });
  if (!sent.ok) return sent;
  const team = parseTeamBody(sent.value);
  return { ok: true, value: team?.member_of?.owner_email ?? "" };
}

/** User-facing line for a failed team request. A mail that was not sent never reads as sent. */
export function teamErrorMessage(error: ApiErrorBody): string {
  if (error.code === "email_not_configured") return "Mail could not be sent.";
  if (error.code === "rate_limited") return "Too many invites were sent. Try again later.";
  return error.message;
}

async function send(method: "POST" | "DELETE", path: string, body?: unknown): Promise<Result<unknown>> {
  try {
    const response = await fetch(path, {
      method,
      headers: csrfHeaders(body !== undefined),
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store",
    });
    const parsed = await parseJson(response);
    if (!response.ok) return { ok: false, error: errorFrom(response.status, parsed) };
    return { ok: true, value: parsed };
  } catch {
    return { ok: false, error: CONNECTION_ERROR };
  }
}

function isAbort(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

async function parseJson(response: Response): Promise<unknown> {
  const text = await response.text();
  if (text.trim() === "") return undefined;
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}

function errorFrom(status: number, body: unknown): ApiErrorBody {
  const record = body !== null && typeof body === "object" ? (body as { error?: { code?: unknown; message?: unknown } }) : {};
  const code = typeof record.error?.code === "string" ? record.error.code : "request_failed";
  const message = typeof record.error?.message === "string" && record.error.message !== "" ? record.error.message : "That request did not work.";
  return { status, code, message };
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

/** `{ team: ... }` as a Team, null for no team, undefined when the body is not readable. */
export function parseTeamBody(body: unknown): Team | null | undefined {
  const outer = record(body);
  if (outer === null || !("team" in outer)) return undefined;
  if (outer["team"] === null) return null;
  const team = record(outer["team"]);
  if (team === null) return undefined;
  const owned = parseOwned(team["owned"]);
  const memberOf = parseMembership(team["member_of"]);
  if (owned === null && memberOf === null) return null;
  return { owned, member_of: memberOf };
}

function parseOwned(value: unknown): OwnedTeam | null {
  const row = record(value);
  if (row === null) return null;
  const seats = record(row["seats"]);
  const members: TeamMember[] = [];
  for (const item of Array.isArray(row["members"]) ? row["members"] : []) {
    const member = record(item);
    if (member === null || typeof member["id"] !== "string" || typeof member["email"] !== "string") continue;
    members.push({
      id: member["id"],
      email: member["email"],
      joined_at: typeof member["joined_at"] === "string" ? member["joined_at"] : "",
      status: member["status"] === "over_limit" ? "over_limit" : "active",
    });
  }
  const invites: TeamInvite[] = [];
  for (const item of Array.isArray(row["invites"]) ? row["invites"] : []) {
    const invite = record(item);
    if (invite === null || typeof invite["id"] !== "string" || typeof invite["email"] !== "string") continue;
    invites.push({ id: invite["id"], email: invite["email"], expires_at: typeof invite["expires_at"] === "string" ? invite["expires_at"] : "" });
  }
  return {
    seats: {
      total: typeof seats?.["total"] === "number" ? seats["total"] : 0,
      used: typeof seats?.["used"] === "number" ? seats["used"] : 1 + members.length,
    },
    members,
    invites,
  };
}

function parseMembership(value: unknown): TeamMembership | null {
  const row = record(value);
  if (row === null || typeof row["owner_email"] !== "string") return null;
  return {
    owner_email: row["owner_email"],
    joined_at: typeof row["joined_at"] === "string" ? row["joined_at"] : "",
    active: row["active"] === true,
  };
}
