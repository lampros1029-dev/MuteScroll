import type { Metadata } from "next";

import { ACCEPTED_LABEL } from "../../lib/upload";

export const metadata: Metadata = {
  title: "Limits",
  description:
    "Anonymous MuteScroll use includes 5 credits per rolling 7 days. One credit covers up to 10 minutes of audio, from a public video link or from an audio or video file you upload. Paid plans are described on the website.",
  alternates: { canonical: "/plans" },
};

export default function PlansPage() {
  return (
    <div className="container page legal">
      <header className="page-head">
        <h1 className="display-small">Limits</h1>
        <p className="section-lede">
          Anonymous use includes 5 credits per rolling 7 days. One credit covers up to 10 minutes of audio.
        </p>
      </header>

      <section aria-labelledby="files">
        <h2 id="files">What a credit works on</h2>
        <p>A public video link, or an audio or video file you upload. Both use credits by length, at the same rate.</p>
        <p>{ACCEPTED_LABEL}</p>
      </section>

      <section aria-labelledby="longer">
        <h2 id="longer">Recordings longer than the limit</h2>
        <p>
          A longer recording is not refused. The transcript starts at the beginning and goes as far as the length limit
          or the remaining credits, whichever comes first. It says how much of the recording it covers, and only that
          part uses credits. Without an account, one transcript covers up to 10 minutes.
        </p>
      </section>

      <section aria-labelledby="paid-plans">
        <h2 id="paid-plans">Paid plans</h2>
        <p>Paid plans are described on the website.</p>
      </section>
    </div>
  );
}
