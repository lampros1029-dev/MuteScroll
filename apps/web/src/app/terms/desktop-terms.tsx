import Link from "next/link";

/** Section 13 of the terms: MuteScroll Desktop. */
export function DesktopTerms() {
  return (
    <section aria-labelledby="desktop">
      <h2 id="desktop">13. MuteScroll Desktop</h2>
      <p>
        MuteScroll Desktop is a free Windows app for non-commercial use. It is licensed to you under the PolyForm
        Noncommercial License 1.0.0 and the MuteScroll Desktop additional terms (together, “the licence”), published on
        the <Link href="/desktop/license">licence page</Link> and shown in the installer. If these terms and the licence
        differ about the app, the licence applies.
      </p>
      <ul>
        <li>
          <strong>No account.</strong> The app does not sign in to MuteScroll and is not part of a plan. Credits, plans
          and refunds in sections 7 and 8 do not apply to it.
        </li>
        <li>
          <strong>Your transcripts stay on your PC.</strong> The app works on files you import. The{" "}
          <Link href="/privacy#desktop">privacy page</Link> explains what leaves your PC and when.
        </li>
        <li>
          <strong>AI answers and summaries.</strong> The app&apos;s answers and summaries are written by an AI model on
          your PC. They can be incomplete or wrong. Each answer shows the transcript lines it used and, when the
          transcript has timestamps, the second they were said. Check the cited lines before you rely on an answer. Do
          not use an answer as legal, medical, financial or other professional advice.
        </li>
        <li>
          <strong>Assistants you connect.</strong> If you connect an assistant, it receives the excerpts it asks for.
          Your use of that assistant is governed by its provider&apos;s terms.
        </li>
        <li>
          <strong>Third-party components.</strong> The app uses an answer engine and models made by others. They are
          licensed under their own terms, listed on the <Link href="/desktop/notices">notices page</Link>.
        </li>
        <li>
          <strong>Updates.</strong> The app checks for updates, downloads them by itself, and installs them when you
          close the app or select Install now. You can turn the check off in Settings.
        </li>
        <li>
          <strong>Liability.</strong> Section 11 applies to the app. In addition, because the app is free, and as far as
          the law allows, we are not liable for a decision you take from an AI answer or a summary. If you are a
          consumer, you keep the rights the law gives you.
        </li>
      </ul>
    </section>
  );
}
