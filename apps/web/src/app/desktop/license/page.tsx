import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { connection } from "next/server";

import { desktopGate } from "../../../lib/desktop-release";
import { EULA_PATH, eulaHref, eulaLanguage, LICENSE_COPY, LicenseView } from "./license-view";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

/**
 * /desktop/license (plan 8.2, 8.4): the MuteScroll Desktop EULA, the same text the installer and
 * the app bundle from apps/desktop/resources/legal. Beta testers must be able to read the licence
 * they accept, so either flag shows it: 404 unless DESKTOP_BETA or DESKTOP_PUBLIC is "true".
 * Never indexed while only the beta flag is on. `?lang=el` shows the Greek file.
 */
export async function generateMetadata({ searchParams }: { readonly searchParams: SearchParams }): Promise<Metadata> {
  await connection();
  const gate = desktopGate();
  const language = eulaLanguage((await searchParams).lang);
  const copy = LICENSE_COPY[language];
  return {
    title: copy.title,
    description: copy.description,
    alternates: {
      canonical: eulaHref(language),
      languages: { en: EULA_PATH, el: eulaHref("el") },
    },
    ...(gate.public ? {} : { robots: { index: false, follow: false } }),
  };
}

export default async function DesktopLicensePage({ searchParams }: { readonly searchParams: SearchParams }) {
  await connection();
  const gate = desktopGate();
  if (!gate.visible) notFound();
  const language = eulaLanguage((await searchParams).lang);
  return <LicenseView language={language} gate={gate} />;
}
