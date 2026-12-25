import Link from "next/link";

import { HomeMotion } from "../../components/cinematic/home-motion";
import { CopyButton } from "../../components/copy-button";
import {
  componentsTotalBytes,
  DESKTOP_COMPONENTS,
  DESKTOP_REPO_URL,
  DESKTOP_REQUIREMENTS,
  formatBytes,
  formatReleaseDate,
  hashCommand,
  type DesktopGate,
  type DesktopRelease,
} from "../../lib/desktop-release";
import { SITE_URL } from "../../lib/site";
import { AssistantGuides } from "./assistant-guides";
import { FAQ, HERO, HERO_LABEL, METADATA_DESCRIPTION, PRIVACY_BOX, STACK, STEPS } from "./desktop-copy";

import "./desktop.css";

export const LICENSE_URL = "https://polyformproject.org/licenses/noncommercial/1.0.0";

/** SoftwareApplication and FAQPage structured data. Download fields appear only once an installer exists. */
export function desktopJsonLd(release: DesktopRelease): readonly Record<string, unknown>[] {
  const installer = release.installer;
  const app: Record<string, unknown> = {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    name: "MuteScroll Desktop",
    operatingSystem: "Windows 10, Windows 11",
    applicationCategory: "UtilitiesApplication",
    description: METADATA_DESCRIPTION,
    url: `${SITE_URL}/desktop`,
    license: LICENSE_URL,
    offers: { "@type": "Offer", price: "0", priceCurrency: "EUR" },
  };
  if (installer !== null) {
    app.softwareVersion = release.version;
    app.downloadUrl = installer.url;
    app.fileSize = formatBytes(installer.sizeBytes);
    if (release.pubDate !== null) app.datePublished = release.pubDate.slice(0, 10);
  }
  const faq = {
    "@context": "https://schema.org",
    "@type": "FAQPage",
    mainEntity: FAQ.map((item) => ({
      "@type": "Question",
      name: item.question,
      acceptedAnswer: { "@type": "Answer", text: item.answer },
    })),
  };
  return [app, faq];
}

/** JSON for a script tag: `<` is escaped so text can never close the tag. */
function scriptJson(value: unknown): string {
  return JSON.stringify(value).replace(/</g, "\\u003c");
}

export function DesktopView({ release, gate }: { readonly release: DesktopRelease; readonly gate: DesktopGate }) {
  const total = formatBytes(componentsTotalBytes());
  return (
    <>
      <HomeMotion />
      <script type="application/ld+json" dangerouslySetInnerHTML={{ __html: scriptJson(desktopJsonLd(release)) }} />

      <section className="cinema-stage" aria-labelledby="desktop-title">
        <div className="cinema-inset">
          <div className="container cinema-frame">
            <p className="cinema-slate">{HERO.slate}</p>
            {gate.public ? null : <p className="draft-badge desktop-beta-badge">Private beta · this page is not listed</p>}
            <h1 id="desktop-title" className="display cinema-title" aria-label={HERO_LABEL}>
              {HERO.lines.map((line) => (
                <span key={line} className="cinema-line" aria-hidden="true" data-motion-text="words">
                  {line}
                </span>
              ))}
            </h1>
            <div className="cinema-copy">
              <p className="lede">{HERO.lede}</p>
              <p className="lede desktop-effort">{HERO.effort}</p>
              <DownloadBlock release={release} />
            </div>
          </div>
        </div>
      </section>

      <section id="what-you-get" className="section container" aria-labelledby="stack-title">
        <div className="section-head">
          <p className="kicker">What you get, free</p>
          <h2 id="stack-title" className="section-title">
            Your transcripts become a library you can question
          </h2>
        </div>
        <ul className="rules desktop-stack" data-reveal-group>
          {STACK.map((item) => (
            <li key={item.title} className="rule" data-reveal-item>
              <h3 className="rule-title">{item.title}</h3>
              <p>{item.body}</p>
            </li>
          ))}
        </ul>
      </section>

      <section id="steps" className="section container" aria-labelledby="steps-title">
        <div className="section-head">
          <p className="kicker">Three steps</p>
          <h2 id="steps-title" className="section-title">
            From a transcript file to an answer with its second
          </h2>
        </div>
        <ol className="steps" data-reveal-group>
          {STEPS.map((step, index) => (
            <li key={step.title} className="step" data-reveal-item>
              <span className="step-number">{String(index + 1).padStart(2, "0")}</span>
              <h3 className="step-title">{step.title}</h3>
              <p>{step.body}</p>
            </li>
          ))}
        </ol>
      </section>

      <section id="downloads" className="section container" aria-labelledby="downloads-title">
        <div className="section-head">
          <h2 id="downloads-title" className="section-title">
            What gets downloaded
          </h2>
          <p className="section-lede">
            The installer comes from GitHub. On first run the app downloads three files, about {total} in all, and
            checks each file&apos;s SHA-256 before it uses it.
          </p>
        </div>
        <div className="table-scroll">
          <table className="data-table">
            <thead>
              <tr>
                <th scope="col">Component</th>
                <th scope="col">What it does</th>
                <th scope="col">Made from</th>
                <th scope="col">Size</th>
                <th scope="col">Downloaded from</th>
                <th scope="col">Licence</th>
              </tr>
            </thead>
            <tbody>
              {DESKTOP_COMPONENTS.map((component) => (
                <tr key={component.id}>
                  <th scope="row">{component.name}</th>
                  <td>{component.purpose}</td>
                  <td className="desktop-nowrap">{component.madeFrom}</td>
                  <td className="desktop-num">{formatBytes(component.sizeBytes)}</td>
                  <td className="desktop-nowrap">{component.source}</td>
                  <td className="desktop-nowrap">{component.license}</td>
                </tr>
              ))}
            </tbody>
            <tfoot>
              <tr>
                <th scope="row">Total</th>
                <td colSpan={2} />
                <td className="desktop-num">{total}</td>
                <td colSpan={2} />
              </tr>
            </tfoot>
          </table>
        </div>
      </section>

      <section id="requirements" className="section container" aria-labelledby="requirements-title">
        <div className="section-head">
          <h2 id="requirements-title" className="section-title">
            System requirements
          </h2>
        </div>
        <div className="table-scroll">
          <table className="data-table">
            <thead>
              <tr>
                <th scope="col" />
                <th scope="col">Minimum</th>
                <th scope="col">Recommended</th>
              </tr>
            </thead>
            <tbody>
              {DESKTOP_REQUIREMENTS.map((row) => (
                <tr key={row.item}>
                  <th scope="row">{row.item}</th>
                  <td>{row.minimum}</td>
                  <td>{row.recommended}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      <section id="verify" className="section container" aria-labelledby="verify-title">
        <div className="section-head">
          <h2 id="verify-title" className="section-title">
            Verify your download
          </h2>
        </div>
        <VerifyBox release={release} />
        <WindowsWarnings release={release} />
      </section>

      <section id="privacy" className="section container" aria-labelledby="privacy-title">
        <div className="notice desktop-privacy">
          <h2 id="privacy-title" className="notice-title">
            {PRIVACY_BOX.title}
          </h2>
          {PRIVACY_BOX.lines.map((line) => (
            <p key={line}>{line}</p>
          ))}
        </div>
      </section>

      <section id="assistants" className="section container" aria-labelledby="assistants-title">
        <div className="section-head">
          <p className="kicker">Connect an assistant</p>
          <h2 id="assistants-title" className="section-title">
            Pick one assistant
          </h2>
          <p className="section-lede">
            The app shows what it will change before it changes it, and it adds one entry, mutescroll-library, that you
            can remove again.
          </p>
        </div>
        <AssistantGuides />
      </section>

      <section id="faq" className="section container" aria-labelledby="faq-title">
        <div className="section-head">
          <p className="kicker">Questions</p>
          <h2 id="faq-title" className="section-title">
            Before you download
          </h2>
        </div>
        <div className="faq" data-reveal-group>
          {FAQ.map((item) => (
            <details key={item.question} className="faq-item" data-reveal-item>
              <summary>{item.question}</summary>
              <p>{item.answer}</p>
            </details>
          ))}
        </div>
        <p className="fine-print desktop-license">
          Licence: <a href={LICENSE_URL}>PolyForm Noncommercial License 1.0.0</a>. Source code:{" "}
          <a href={DESKTOP_REPO_URL}>GitHub</a>.
        </p>
      </section>

      <section className="closing-band" aria-labelledby="closing-title">
        <div className="container closing">
          <h2 id="closing-title" className="section-title">
            Need a transcript first?
          </h2>
          <p className="section-lede">
            Paste a public video link or upload a recording on MuteScroll, export the transcript, and drop it into the
            app.
          </p>
          <Link href="/try" className="btn btn-primary btn-large" data-magnetic>
            Open the transcriber
          </Link>
        </div>
      </section>
    </>
  );
}

function DownloadBlock({ release }: { readonly release: DesktopRelease }) {
  const installer = release.installer;
  if (installer === null) {
    return (
      <div className="desktop-download">
        <p className="fine-print" role="status">
          The first build is being tested. The download appears here when it is ready.
        </p>
      </div>
    );
  }
  const parts = [`v${release.version}`, formatBytes(installer.sizeBytes)];
  if (release.pubDate !== null) parts.push(formatReleaseDate(release.pubDate));
  return (
    <div className="desktop-download">
      <a className="btn btn-primary btn-large" href={installer.url} data-magnetic>
        Download for Windows (64-bit)
      </a>
      <p className="meta-line desktop-download-meta">{parts.join(" · ")}</p>
      <p className="fine-print">
        <a href="#verify">Verify your download</a>
      </p>
    </div>
  );
}

/** Browser and SmartScreen prompts before the first run. Shared with /desktop/beta. */
export function WindowsWarnings({ release }: { readonly release: DesktopRelease }) {
  return (
    <>
      <h3 className="section-title-small desktop-subhead">What Windows may show</h3>
      <ul className="desktop-list">
        <li>Your browser may say the file is not commonly downloaded. Open the download list and choose Keep.</li>
        <li>
          {release.signer === null
            ? "This app is not code-signed, so Windows SmartScreen shows “Unknown publisher”. Check the SHA-256 first, then select More info and Run anyway."
            : `Windows SmartScreen may ask before the first run. Check that the publisher reads ${release.signer}, then select More info and Run anyway.`}
        </li>
        {release.signer === null ? (
          <li>
            If Smart App Control is on in Windows 11, it may block the installer or the app. Windows has no exception
            for one app, so MuteScroll Desktop may not run on that PC. To check, open Windows Security, then App &amp;
            browser control. We do not ask you to turn it off.
          </li>
        ) : null}
      </ul>
    </>
  );
}

/** SHA-256, publisher and the PowerShell check for a published installer. Shared with /desktop/beta. */
export function VerifyBox({ release }: { readonly release: DesktopRelease }) {
  const installer = release.installer;
  if (installer === null) {
    return (
      <p className="section-lede">
        When the installer is published, its SHA-256, its publisher and the command to check them appear here.
      </p>
    );
  }
  const command = hashCommand(installer.fileName);
  return (
    <div className="desktop-verify">
      <dl className="desktop-facts">
        <div>
          <dt>File</dt>
          <dd>
            <code>{installer.fileName}</code>
          </dd>
        </div>
        <div>
          <dt>SHA-256</dt>
          <dd>
            <code className="desktop-hash">{installer.sha256}</code>
            <CopyButton label="Copy SHA-256" value={installer.sha256} className="btn btn-small" />
          </dd>
        </div>
        <div>
          <dt>Publisher</dt>
          <dd>{release.signer ?? "Unknown publisher (not code-signed)"}</dd>
        </div>
        <div>
          <dt>Checksums</dt>
          <dd>
            <a href={installer.sha256SumsUrl}>SHA256SUMS</a>
          </dd>
        </div>
      </dl>
      <p>In PowerShell, in the folder that holds the file, run:</p>
      <p className="endpoint-url">
        <code>{command}</code>
      </p>
      <CopyButton label="Copy command" value={command} className="btn" />
      <p className="fine-print">
        The Hash it prints must match the SHA-256 above. PowerShell prints the letters in capitals; that is the same
        value.
      </p>
    </div>
  );
}
