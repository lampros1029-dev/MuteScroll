import type { Metadata } from "next";

import { TeamJoin } from "../../../components/account/team-join";

export const metadata: Metadata = {
  title: "Join a team",
  description: "Accept an invite to a MuteScroll team.",
  robots: { index: false, follow: false },
};

interface TeamJoinPageProps {
  readonly searchParams: Promise<Record<string, string | string[] | undefined>>;
}

export default async function TeamJoinPage({ searchParams }: TeamJoinPageProps) {
  const params = await searchParams;
  return (
    <div className="container page legal">
      <header className="page-head">
        <h1 className="display-small">Join a team</h1>
        <p className="section-lede">You were invited to a MuteScroll team. Sign in with the invited email address to accept.</p>
      </header>
      <TeamJoin token={first(params["token"])} />
    </div>
  );
}

function first(value: string | string[] | undefined): string | undefined {
  if (Array.isArray(value)) return value[0];
  return value;
}
