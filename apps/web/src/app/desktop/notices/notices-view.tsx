import Link from "next/link";

import { DESKTOP_COMPONENTS, type DesktopComponent, type DesktopGate } from "../../../lib/desktop-release";
import { INSTALLER_NOTICES, NOTICES_FILE } from "./notices-data";

import "../desktop.css";

export const NOTICES_TITLE = "MuteScroll Desktop third-party notices";
export const NOTICES_DESCRIPTION =
  "The third-party software and model files in MuteScroll Desktop, with their versions, licences and download sources.";

/** An address without its scheme, for link text. */
function shortUrl(url: string): string {
  return url.replace(/^https:\/\//, "");
}

export function NoticesView({
  gate,
  components = DESKTOP_COMPONENTS,
}: {
  readonly gate: DesktopGate;
  readonly components?: readonly DesktopComponent[];
}) {
  return (
    <div className="container page legal desktop-legal">
      <header className="page-head">
        {gate.public ? null : <p className="draft-badge">Private beta · this page is not listed</p>}
        <h1 className="display-small">{NOTICES_TITLE}</h1>
        <p className="section-lede">
          MuteScroll Desktop is licensed under the PolyForm Noncommercial License 1.0.0 (
          <Link href="/desktop/license">the licence</Link>). The components below keep their own licences.
        </p>
      </header>

      <section aria-labelledby="notices-components">
        <h2 id="notices-components">Runtime and models ({components.length})</h2>
        <p>The app downloads these files on first run and checks each file&apos;s SHA-256 before it uses it.</p>
        {components.map((component) => (
          <section key={component.id} className="desktop-notice" aria-labelledby={`notice-${component.id}`}>
            <h3 id={`notice-${component.id}`} className="desktop-legal-h3">
              {component.madeFrom}
            </h3>
            <dl className="desktop-facts">
              <div>
                <dt>In the app</dt>
                <dd>
                  {component.name}: {component.purpose}
                </dd>
              </div>
              <div>
                <dt>Version</dt>
                <dd>
                  <code>{component.version}</code>
                </dd>
              </div>
              <div>
                <dt>File</dt>
                <dd>
                  <code>{component.file}</code>
                </dd>
              </div>
              <div>
                <dt>Licence</dt>
                <dd>
                  {component.license} · <a href={component.licenseUrl}>{shortUrl(component.licenseUrl)}</a>
                </dd>
              </div>
              {component.notice ? (
                <div>
                  <dt>Notice</dt>
                  <dd>{component.notice}</dd>
                </div>
              ) : null}
              <div>
                <dt>Source</dt>
                <dd>
                  <ul className="desktop-notice-urls">
                    {component.urls.map((url) => (
                      <li key={url}>
                        <a href={url}>{shortUrl(url)}</a>
                      </li>
                    ))}
                  </ul>
                </dd>
              </div>
            </dl>
          </section>
        ))}
      </section>

      <section aria-labelledby="notices-installer">
        <h2 id="notices-installer">Installer and Windows components ({INSTALLER_NOTICES.length})</h2>
        <ul>
          {INSTALLER_NOTICES.map((entry) => (
            <li key={entry.name}>
              <strong>{[entry.name, entry.version].filter((part) => part !== "").join(" ")}</strong>
              <span className="desktop-notice-line">
                Licence: {entry.license ?? "vendor terms"}. <a href={entry.url}>{shortUrl(entry.url)}</a>
              </span>
              {entry.note === null ? null : <span className="desktop-notice-line">{entry.note}</span>}
            </li>
          ))}
        </ul>
      </section>

      <section aria-labelledby="notices-packages">
        <h2 id="notices-packages">Rust crates and JavaScript packages</h2>
        <p>
          Every release lists the Rust crates and JavaScript packages built into it, with their versions, their licences
          and the full licence texts, in <code>{NOTICES_FILE}</code> in the install folder. The release build writes that
          file from the packages it compiled.
        </p>
      </section>

      <p className="fine-print">
        <Link href="/desktop/license">MuteScroll Desktop licence</Link> · <Link href="/desktop">MuteScroll Desktop</Link>
      </p>
    </div>
  );
}
