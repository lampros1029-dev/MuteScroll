import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { connection } from "next/server";

import { DESKTOP_RELEASE, desktopGate } from "../../lib/desktop-release";
import { METADATA_DESCRIPTION } from "./desktop-copy";
import { DesktopView } from "./desktop-view";

/**
 * /desktop (plan 8.2). Hidden: 404 unless DESKTOP_PUBLIC or DESKTOP_BETA is "true" on the
 * running service. `connection()` makes the flags request-time values; without it, `next build`
 * would prerender the page once with whatever the build saw (the web Dockerfile passes no
 * DESKTOP_* build arguments), and flipping the flag later would change nothing.
 * Not in the sitemap while hidden. Beta-only: rendered, never indexed.
 */
export async function generateMetadata(): Promise<Metadata> {
  await connection();
  const gate = desktopGate();
  return {
    title: "MuteScroll Desktop",
    description: METADATA_DESCRIPTION,
    alternates: { canonical: "/desktop" },
    ...(gate.public ? {} : { robots: { index: false, follow: false } }),
  };
}

export default async function DesktopPage() {
  await connection();
  const gate = desktopGate();
  if (!gate.visible) notFound();
  return <DesktopView release={DESKTOP_RELEASE} gate={gate} />;
}
