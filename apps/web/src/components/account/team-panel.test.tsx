// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { TeamJoin } from "./team-join";
import { TeamPanel } from "./team-panel";

interface Call {
  readonly url: string;
  readonly method: string;
  readonly body: unknown;
  readonly csrf: string | null;
}

function jsonResponse(status: number, body: unknown): Response {
  return {
    status,
    ok: status >= 200 && status < 300,
    text: async () => (body === undefined ? "" : JSON.stringify(body)),
  } as unknown as Response;
}

type Handler = (call: Call) => Response | undefined;

/** Stubs fetch. `handler` answers first; unanswered calls get 404. Every call is recorded. */
function stubFetch(handler: Handler): Call[] {
  const calls: Call[] = [];
  document.cookie = "ms_csrf=csrf-test";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const headers = (init?.headers ?? {}) as Record<string, string>;
      const call: Call = {
        url,
        method: init?.method ?? "GET",
        body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
        csrf: headers["x-csrf-token"] ?? null,
      };
      calls.push(call);
      return handler(call) ?? jsonResponse(404, {});
    }),
  );
  return calls;
}

function ownedTeam(overrides: Record<string, unknown> = {}) {
  return {
    team: {
      role: "owner",
      owned: {
        seats: { total: 3, used: 2 },
        members: [{ id: "tm_1", email: "dana@example.test", joined_at: "2026-11-20T10:00:00.000Z", status: "active" }],
        invites: [],
        ...overrides,
      },
      member_of: null,
    },
  };
}

function memberTeam(active = true) {
  return { team: { role: "member", owned: null, member_of: { owner_email: "owner@example.test", joined_at: "2026-11-20T10:00:00.000Z", active } } };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("TeamPanel", () => {
  it("shows nothing to an account that is in no team", async () => {
    const calls = stubFetch((call) => (call.url === "/api/v1/team" ? jsonResponse(200, { team: null }) : undefined));
    const { container } = render(<TeamPanel />);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(container.textContent).toBe("");
  });

  it("shows nothing when the visitor is signed out or the API has no team route", async () => {
    for (const status of [401, 404]) {
      const calls = stubFetch(() => jsonResponse(status, { error: { code: "x", message: "nope" } }));
      const { container, unmount } = render(<TeamPanel />);
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(container.textContent).toBe("");
      unmount();
    }
  });

  it("shows an owner the seats, the members and the pending invites, with no price", async () => {
    stubFetch((call) =>
      call.url === "/api/v1/team"
        ? jsonResponse(200, ownedTeam({ invites: [{ id: "tinv_1", email: "sam@example.test", expires_at: "2026-12-15T10:00:00.000Z" }], seats: { total: 4, used: 2 } }))
        : undefined,
    );
    const { container } = render(<TeamPanel />);
    expect(await screen.findByRole("heading", { name: "Team members" })).toBeTruthy();
    expect(screen.getByText("2 of 4 seats used")).toBeTruthy();
    expect(screen.getByText("dana@example.test")).toBeTruthy();
    expect(screen.getByText("Joined Nov 20, 2026")).toBeTruthy();
    expect(screen.getByText("sam@example.test")).toBeTruthy();
    expect(screen.getByText("Expires Dec 15, 2026")).toBeTruthy();
    expect(screen.getByText(/1 seat is free/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove dana@example.test" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Revoke the invite to sam@example.test" })).toBeTruthy();
    expect(container.textContent ?? "").not.toMatch(/\$|per month|per year|upgrade/i);
  });

  it("sends an invite with the CSRF header and reloads the list", async () => {
    let invited = false;
    const calls = stubFetch((call) => {
      if (call.url === "/api/v1/team") {
        return jsonResponse(200, ownedTeam(invited ? { invites: [{ id: "tinv_9", email: "new@example.test", expires_at: "2026-12-15T10:00:00.000Z" }] } : {}));
      }
      if (call.url === "/api/v1/team/invites" && call.method === "POST") {
        invited = true;
        return jsonResponse(201, { invite: { id: "tinv_9", email: "new@example.test", expires_at: "2026-12-15T10:00:00.000Z" } });
      }
      return undefined;
    });
    render(<TeamPanel />);
    const input = (await screen.findByLabelText("Email address")) as HTMLInputElement;
    fireEvent.change(input, { target: { value: "  new@example.test " } });
    fireEvent.click(screen.getByRole("button", { name: "Send invite" }));
    expect(await screen.findByText("Invite sent to new@example.test.")).toBeTruthy();
    const post = calls.find((call) => call.method === "POST");
    expect(post).toMatchObject({ url: "/api/v1/team/invites", body: { email: "new@example.test" }, csrf: "csrf-test" });
    expect(await screen.findByText("Expires Dec 15, 2026")).toBeTruthy();
    // Every seat now has a person or an invite, so the form gives way to the reason.
    expect(screen.queryByLabelText("Email address")).toBeNull();
    expect(screen.getByText(/Every seat is in use or has a pending invite/)).toBeTruthy();
  });

  it("never says an invite was sent when the mail could not go out", async () => {
    stubFetch((call) => {
      if (call.url === "/api/v1/team") return jsonResponse(200, ownedTeam());
      if (call.method === "POST") return jsonResponse(503, { error: { code: "email_not_configured", message: "Email is not configured." } });
      return undefined;
    });
    render(<TeamPanel />);
    fireEvent.change(await screen.findByLabelText("Email address"), { target: { value: "new@example.test" } });
    fireEvent.click(screen.getByRole("button", { name: "Send invite" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Mail could not be sent.");
    expect(screen.queryByText(/Invite sent/)).toBeNull();
    // The typed address is kept for another try.
    expect((screen.getByLabelText("Email address") as HTMLInputElement).value).toBe("new@example.test");
  });

  it("shows the API's reason when an invite is refused", async () => {
    stubFetch((call) => {
      if (call.url === "/api/v1/team") return jsonResponse(200, ownedTeam());
      if (call.method === "POST") return jsonResponse(409, { error: { code: "already_in_team", message: "This person is already in your team." } });
      return undefined;
    });
    render(<TeamPanel />);
    fireEvent.change(await screen.findByLabelText("Email address"), { target: { value: "dana@example.test" } });
    fireEvent.click(screen.getByRole("button", { name: "Send invite" }));
    expect((await screen.findByRole("alert")).textContent).toBe("This person is already in your team.");
  });

  it("removes a member and revokes an invite by their row ids", async () => {
    const gone = new Set<string>();
    const calls = stubFetch((call) => {
      if (call.url === "/api/v1/team") {
        return jsonResponse(
          200,
          ownedTeam({
            members: gone.has("tm_1") ? [] : [{ id: "tm_1", email: "dana@example.test", joined_at: "", status: "active" }],
            invites: gone.has("tinv_1") ? [] : [{ id: "tinv_1", email: "sam@example.test", expires_at: "" }],
          }),
        );
      }
      if (call.method === "DELETE") {
        gone.add(call.url.split("/").pop() ?? "");
        return jsonResponse(204, undefined);
      }
      return undefined;
    });
    render(<TeamPanel />);
    fireEvent.click(await screen.findByRole("button", { name: "Remove dana@example.test" }));
    expect(await screen.findByText("dana@example.test was removed from the team.")).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole("button", { name: "Remove dana@example.test" })).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Revoke the invite to sam@example.test" }));
    expect(await screen.findByText("The invite to sam@example.test was revoked.")).toBeTruthy();
    const deletes = calls.filter((call) => call.method === "DELETE");
    expect(deletes.map((call) => call.url)).toEqual(["/api/v1/team/members/tm_1", "/api/v1/team/invites/tinv_1"]);
    expect(deletes.every((call) => call.csrf === "csrf-test")).toBe(true);
  });

  it("tells the owner who is over the seat limit", async () => {
    stubFetch((call) =>
      call.url === "/api/v1/team"
        ? jsonResponse(
            200,
            ownedTeam({
              seats: { total: 3, used: 4 },
              members: [
                { id: "tm_1", email: "a@example.test", joined_at: "2026-10-01T00:00:00.000Z", status: "active" },
                { id: "tm_2", email: "b@example.test", joined_at: "2026-10-02T00:00:00.000Z", status: "active" },
                { id: "tm_3", email: "c@example.test", joined_at: "2026-10-03T00:00:00.000Z", status: "over_limit" },
              ],
            }),
          )
        : undefined,
    );
    render(<TeamPanel />);
    expect(await screen.findByText("4 of 3 seats used")).toBeTruthy();
    expect(screen.getByText("Over the seat limit")).toBeTruthy();
    expect(screen.getByText(/The team has more members than seats/)).toBeTruthy();
    expect(screen.queryByLabelText("Email address")).toBeNull();
  });

  it("shows a former Team owner a paused team they can still clear, with no invite form", async () => {
    const calls = stubFetch((call) => {
      if (call.url === "/api/v1/team" && call.method === "GET") {
        return jsonResponse(200, ownedTeam({ seats: { total: 0, used: 2 }, members: [{ id: "tm_1", email: "dana@example.test", joined_at: "2026-11-20T10:00:00.000Z", status: "over_limit" }] }));
      }
      if (call.url === "/api/v1/team/members/tm_1" && call.method === "DELETE") return jsonResponse(204, undefined);
      return undefined;
    });
    render(<TeamPanel />);
    expect(await screen.findByText(/the team is paused/)).toBeTruthy();
    expect(screen.getByText("Paused")).toBeTruthy();
    expect(screen.queryByText(/seats used/)).toBeNull();
    expect(screen.queryByLabelText("Email address")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(calls.some((call) => call.method === "DELETE" && call.url === "/api/v1/team/members/tm_1")).toBe(true));
  });

  it("shows a member whose team it is and that the credits are the team's, with nothing to manage", async () => {
    stubFetch((call) => (call.url === "/api/v1/team" ? jsonResponse(200, memberTeam()) : undefined));
    const { container } = render(<TeamPanel />);
    expect(await screen.findByRole("heading", { name: "Your team" })).toBeTruthy();
    expect(screen.getByText("owner@example.test")).toBeTruthy();
    expect(screen.getByText(/the credits shown on this page are the team’s/)).toBeTruthy();
    expect(screen.queryByLabelText("Email address")).toBeNull();
    expect(screen.queryByRole("button", { name: /Remove|Revoke/ })).toBeNull();
    expect(container.textContent ?? "").not.toMatch(/\$|upgrade/i);
  });

  it("tells a member when the team has no seat for them", async () => {
    stubFetch((call) => (call.url === "/api/v1/team" ? jsonResponse(200, memberTeam(false)) : undefined));
    render(<TeamPanel />);
    expect(await screen.findByText(/This team has no seat for you right now/)).toBeTruthy();
    expect(screen.queryByText(/credits shown on this page are the team/)).toBeNull();
    expect(screen.getByRole("button", { name: "Leave team" })).toBeTruthy();
  });

  it("asks before leaving, then leaves and reloads the page's account", async () => {
    const calls = stubFetch((call) => {
      if (call.url === "/api/v1/team") return jsonResponse(200, memberTeam());
      if (call.url === "/api/v1/team/leave") return jsonResponse(204, undefined);
      return undefined;
    });
    const onLeft = vi.fn();
    render(<TeamPanel onLeft={onLeft} />);
    fireEvent.click(await screen.findByRole("button", { name: "Leave team" }));
    expect(calls.some((call) => call.method === "POST")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Leave team" }));
    fireEvent.click(screen.getByRole("button", { name: "Leave the team" }));
    await waitFor(() => expect(onLeft).toHaveBeenCalledTimes(1));
    expect(calls.find((call) => call.method === "POST")).toMatchObject({ url: "/api/v1/team/leave", csrf: "csrf-test" });
    expect(screen.queryByRole("heading", { name: "Your team" })).toBeNull();
  });

  it("reports a team that could not be loaded", async () => {
    stubFetch(() => jsonResponse(500, { error: { code: "internal", message: "Something went wrong on our side." } }));
    render(<TeamPanel />);
    expect((await screen.findByRole("alert")).textContent).toBe("Something went wrong on our side.");
  });
});

describe("TeamJoin", () => {
  const me = { email: "reader@example.test", plan: "free", credits: { remaining: 20, resets_at: "2027-01-01T00:00:00.000Z" } };

  it("refuses a link with no token without calling the API", () => {
    const calls = stubFetch(() => undefined);
    render(<TeamJoin token={undefined} />);
    expect(screen.getByRole("alert").textContent).toBe("This invite link is not valid or has expired.");
    expect(calls).toEqual([]);
  });

  it("sends a signed-out visitor to sign in or sign up, and back to this link", async () => {
    stubFetch((call) => (call.url === "/api/v1/me" ? jsonResponse(401, {}) : undefined));
    render(<TeamJoin token="tok_abc-123" />);
    const signIn = (await screen.findByRole("link", { name: "Sign in" })) as HTMLAnchorElement;
    const signUp = screen.getByRole("link", { name: "Create an account" }) as HTMLAnchorElement;
    const next = encodeURIComponent("/team/join?token=tok_abc-123");
    expect(signIn.getAttribute("href")).toBe(`/login?next=${next}`);
    expect(signUp.getAttribute("href")).toBe(`/signup?next=${next}`);
    expect(screen.queryByRole("button", { name: "Join the team" })).toBeNull();
  });

  it("accepts only on a click, then shows whose team was joined", async () => {
    const calls = stubFetch((call) => {
      if (call.url === "/api/v1/me") return jsonResponse(200, me);
      if (call.url === "/api/v1/team/accept") return jsonResponse(200, memberTeam());
      return undefined;
    });
    render(<TeamJoin token="tok_abc" />);
    expect(await screen.findByText("reader@example.test")).toBeTruthy();
    expect(calls.some((call) => call.method === "POST")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Join the team" }));
    expect((await screen.findByRole("status")).textContent).toBe("You joined the team of owner@example.test.");
    expect(calls.find((call) => call.method === "POST")).toMatchObject({ url: "/api/v1/team/accept", body: { token: "tok_abc" }, csrf: "csrf-test" });
    expect((screen.getByRole("link", { name: "Go to your account" }) as HTMLAnchorElement).getAttribute("href")).toBe("/account");
  });

  it.each([
    ["invalid_request", 400, "This invite link is not valid or has expired.", null],
    ["forbidden", 403, "This invite was sent to a different email address. Sign in with that address to accept it.", "Sign in with a different account"],
    ["email_not_verified", 403, "Confirm your email address first, then open the invite link again.", "account page"],
    ["seats_full", 409, "This team has no free seat. Ask the team owner to make room.", null],
    ["already_in_team", 409, "You are already in a team. Leave it before joining another.", null],
  ])("shows the reason for %s and does not claim a join", async (code, status, message, link) => {
    stubFetch((call) => {
      if (call.url === "/api/v1/me") return jsonResponse(200, me);
      if (call.url === "/api/v1/team/accept") return jsonResponse(status, { error: { code, message } });
      return undefined;
    });
    render(<TeamJoin token="tok_abc" />);
    fireEvent.click(await screen.findByRole("button", { name: "Join the team" }));
    expect((await screen.findByRole("alert")).textContent).toBe(message);
    expect(screen.queryByText(/You joined/)).toBeNull();
    if (link !== null) expect(screen.getByRole("link", { name: link })).toBeTruthy();
  });
});
