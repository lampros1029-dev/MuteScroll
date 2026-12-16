import type { Metadata } from "next";

import { TryClient } from "../../components/try/try-client";
import { normalizeLink } from "../../lib/platform";

export const metadata: Metadata = {
  title: "Transcribe a video or audio file",
  description:
    "Paste a public video link, or upload an audio or video file, to get a timestamped transcript with flagged uncertain words.",
  alternates: { canonical: "/try" },
};

interface TryPageProps {
  readonly searchParams: Promise<Record<string, string | string[] | undefined>>;
}

function first(value: string | string[] | undefined): string | undefined {
  if (Array.isArray(value)) return value[0];
  return value;
}

export default async function TryPage({ searchParams }: TryPageProps) {
  const params = await searchParams;
  const rawUrl = first(params["url"]);
  const rawJob = first(params["job"]);
  const initialUrl = rawUrl === undefined ? undefined : (normalizeLink(rawUrl) ?? rawUrl);
  const initialJobId = rawJob === undefined ? undefined : rawJob.trim();

  return (
    <div className="container page try-page">
      <header className="page-head">
        <h1 className="display-small">Transcribe a video or audio file</h1>
        <p className="section-lede">
          Paste a public video link, or upload a voice note, an interview, a meeting, a podcast or a lecture as a file.
          MuteScroll reads a public video link when it can reach it. Other links get the one-time upload path. You get a
          timestamped transcript, with uncertain words flagged, that you can copy or export.
        </p>
      </header>
      <TryClient initialUrl={initialUrl} initialJobId={initialJobId} />
    </div>
  );
}
