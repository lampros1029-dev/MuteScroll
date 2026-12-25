import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { connection } from "next/server";

import { DESKTOP_RELEASE, desktopGate } from "../../../lib/desktop-release";
import { BETA_DESCRIPTION, BETA_TITLE, BetaView } from "./beta-view";

/**
 * /desktop/beta (plan 8.2, D20 override in docs/desktop/local-diagnostics-choice.md): the
 * pre-release download, the installer check and the local diagnostics file. Rendered only when
 * DESKTOP_BETA is "true"; DESKTOP_PUBLIC alone does not open it. Never indexed and not linked
 * from the site. `connection()` keeps the flag a request-time value (see ../page.tsx).
 */
export async function generateMetadata(): Promise<Metadata> {
  await connection();
  return {
    title: BETA_TITLE,
    description: BETA_DESCRIPTION,
    robots: { index: false, follow: false },
  };
}

export default async function DesktopBetaPage() {
  await connection();
  if (!desktopGate().beta) notFound();
  return <BetaView release={DESKTOP_RELEASE} />;
}
