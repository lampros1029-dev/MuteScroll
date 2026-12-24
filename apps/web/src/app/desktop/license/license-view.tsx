import Link from "next/link";

import type { DesktopGate } from "../../../lib/desktop-release";
import { EULA_EL, EULA_EN } from "./eula-text";
import { LegalMarkdown, parseLegalMarkdown, type LegalBlock } from "./legal-markdown";

import "../desktop.css";

export type EulaLanguage = "en" | "el";

/** `?lang=el` shows the Greek text; every other value shows the English one. */
export function eulaLanguage(value: string | string[] | undefined): EulaLanguage {
  return value === "el" ? "el" : "en";
}

export const EULA_PATH = "/desktop/license";

export function eulaHref(language: EulaLanguage): string {
  return language === "el" ? `${EULA_PATH}?lang=el` : EULA_PATH;
}

/** Page text around the EULA. The EULA itself is the file from apps/desktop, unchanged. */
export const LICENSE_COPY = {
  en: {
    title: "MuteScroll Desktop licence",
    lede: "The licence you accept when you install MuteScroll Desktop. The app is free for non-commercial use. The installer and the app show the same text.",
    badge: "Private beta · this page is not listed",
    notices: "Third-party components keep their own licences:",
    noticesLink: "third-party notices",
    description: "The MuteScroll Desktop licence: PolyForm Noncommercial License 1.0.0, free for non-commercial use.",
  },
  el: {
    title: "MuteScroll Desktop: άδεια χρήσης",
    lede: "Η άδεια που αποδέχεσαι όταν εγκαθιστάς το MuteScroll Desktop. Η εφαρμογή είναι δωρεάν για μη εμπορική χρήση. Το πρόγραμμα εγκατάστασης και η εφαρμογή δείχνουν το ίδιο κείμενο.",
    badge: "Κλειστή beta · η σελίδα δεν είναι καταχωρισμένη",
    notices: "Τα στοιχεία τρίτων κρατούν τις δικές τους άδειες:",
    noticesLink: "σημειώσεις τρίτων",
    description: "Η άδεια χρήσης του MuteScroll Desktop: PolyForm Noncommercial License 1.0.0, δωρεάν για μη εμπορική χρήση.",
  },
} as const satisfies Record<EulaLanguage, Record<string, string>>;

export function eulaSource(language: EulaLanguage): string {
  return language === "el" ? EULA_EL : EULA_EN;
}

/** The licence text before its first heading, and the official PolyForm text from there on. */
function splitAtFirstHeading(blocks: readonly LegalBlock[]): [readonly LegalBlock[], readonly LegalBlock[]] {
  const first = blocks.findIndex((block) => block.kind === "heading");
  return first < 0 ? [blocks, []] : [blocks.slice(0, first), blocks.slice(first)];
}

export function LicenseView({ language, gate }: { readonly language: EulaLanguage; readonly gate: DesktopGate }) {
  const copy = LICENSE_COPY[language];
  const [preamble, official] = splitAtFirstHeading(parseLegalMarkdown(eulaSource(language)));
  return (
    <div className="container page legal desktop-legal" lang={language}>
      <header className="page-head">
        {gate.public ? null : <p className="draft-badge">{copy.badge}</p>}
        <h1 className="display-small">{copy.title}</h1>
        <p className="section-lede">{copy.lede}</p>
        <nav className="desktop-legal-langs" aria-label={language === "el" ? "Γλώσσα" : "Language"}>
          <Link href={eulaHref("en")} lang="en" hrefLang="en" aria-current={language === "en" ? "page" : undefined}>
            English
          </Link>
          <Link href={eulaHref("el")} lang="el" hrefLang="el" aria-current={language === "el" ? "page" : undefined}>
            Ελληνικά
          </Link>
        </nav>
      </header>

      <article className="desktop-legal-text" aria-label={copy.title}>
        <LegalMarkdown blocks={preamble} />
        {/* The official licence text is English in both files. */}
        <div className="desktop-legal-text" lang="en">
          <LegalMarkdown blocks={official} />
        </div>
      </article>

      <p className="fine-print">
        {copy.notices} <Link href="/desktop/notices">{copy.noticesLink}</Link>.
      </p>
    </div>
  );
}
