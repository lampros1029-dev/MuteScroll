import Link from "next/link";

import { CopyButton } from "../../../components/copy-button";
import { DESKTOP_REPO_URL, hashCommand, type DesktopRelease } from "../../../lib/desktop-release";
import { VerifyBox, WindowsWarnings } from "../desktop-view";

import "../desktop.css";

/** GitHub lists pre-releases here; the release workflow marks -beta.N and -rc.N tags as pre-releases. */
export const RELEASES_URL = `${DESKTOP_REPO_URL}/releases`;

/** Every installer is named MuteScrollDesktop_<version>_x64-setup.exe; Get-FileHash accepts the wildcard. */
export const INSTALLER_PATTERN = "MuteScrollDesktop_*_x64-setup.exe";

/** Where Help → Create diagnostics file writes the zip (paths::diagnostics_dir under the default data root). */
export const DIAGNOSTICS_FOLDER = "%LOCALAPPDATA%\\MuteScrollDesktop\\diagnostics";

export const BETA_TITLE = "MuteScroll Desktop beta";
export const BETA_DESCRIPTION = "Pre-release builds of MuteScroll Desktop for testers.";

export function BetaView({ release }: { readonly release: DesktopRelease }) {
  return (
    <div className="container page desktop-beta">
      <header className="page-head">
        <p className="draft-badge">Private beta · this page is not listed</p>
        <h1 className="display-small">{BETA_TITLE}</h1>
        <p className="section-lede">
          Pre-release builds for testers. They are free for non-commercial use, and they can change before the first
          public release.
        </p>
      </header>

      <section id="download" className="desktop-beta-section" aria-labelledby="beta-download-title">
        <h2 id="beta-download-title" className="section-title">
          Download the pre-release build
        </h2>
        <ol className="desktop-guide-steps">
          <li>Open the releases page on GitHub.</li>
          <li>Pick the newest release marked Pre-release.</li>
          <li>
            Download the installer, the file whose name ends in <code>_x64-setup.exe</code>, and{" "}
            <code>SHA256SUMS</code> from the same release.
          </li>
        </ol>
        <p>
          <a className="btn btn-primary" href={RELEASES_URL}>
            Open the releases page
          </a>
        </p>
        <p className="fine-print">
          Installing means you accept the <Link href="/desktop/license">MuteScroll Desktop licence</Link>. The installer
          shows the same text.
        </p>
      </section>

      <section id="verify" className="desktop-beta-section" aria-labelledby="beta-verify-title">
        <h2 id="beta-verify-title" className="section-title">
          Verify the installer
        </h2>
        {release.installer === null ? <PreReleaseVerify /> : <VerifyBox release={release} />}
        <WindowsWarnings release={release} />
      </section>

      <section id="diagnostics" className="desktop-beta-section" aria-labelledby="beta-diagnostics-title">
        <h2 id="beta-diagnostics-title" className="section-title">
          If something goes wrong: the diagnostics file
        </h2>
        <p>
          Diagnostics stay on this PC. The app never sends them. Sharing the file is your choice, and you do it
          yourself.
        </p>
        <ol className="desktop-guide-steps">
          <li>In MuteScroll Desktop, open Help and select Create diagnostics file.</li>
          <li>Select Preview to read what the file holds.</li>
          <li>
            Select Open diagnostics folder. File Explorer shows the file. Copy path copies where the file is instead.
          </li>
          <li>If you choose to share it, copy the .zip file from that folder and pass it on yourself.</li>
        </ol>
        <p>By default the folder is:</p>
        <p className="endpoint-url">
          <code>{DIAGNOSTICS_FOLDER}</code>
        </p>
        <CopyButton label="Copy folder path" value={DIAGNOSTICS_FOLDER} className="btn btn-small" />
      </section>

      <nav className="fine-print desktop-beta-links" aria-label="MuteScroll Desktop">
        <Link href="/desktop/license">Licence</Link> · <Link href="/desktop/notices">Third-party notices</Link> ·{" "}
        <Link href="/desktop">About MuteScroll Desktop</Link>
      </nav>
    </div>
  );
}

/** Before DESKTOP_RELEASE carries a published installer: check against the release's SHA256SUMS. */
function PreReleaseVerify() {
  const command = hashCommand(INSTALLER_PATTERN);
  return (
    <div className="desktop-verify">
      <p>
        <code>SHA256SUMS</code> has one line per file in the release: the SHA-256, then the file name.
      </p>
      <p>In PowerShell, in the folder that holds the installer, run:</p>
      <p className="endpoint-url">
        <code>{command}</code>
      </p>
      <CopyButton label="Copy command" value={command} className="btn" />
      <p className="fine-print">
        The Hash it prints must match the line for the installer in SHA256SUMS. PowerShell prints the letters in
        capitals; that is the same value. If the two differ, delete the file and do not run it.
      </p>
    </div>
  );
}
