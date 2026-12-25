"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import { createTranscription, fetchJob, uploadFile } from "../../lib/api/client";
import { describeFailure, type FailureView } from "../../lib/api/errors";
import type { Failure, Outcome, Transcription } from "../../lib/api/types";
import { formatDuration } from "../../lib/format";
import { takeHandedLink } from "../../lib/handed-link";
import {
  DEFAULT_POLL_INTERVAL_MS,
  DEFAULT_POLL_TIMEOUT_MS,
  pollUntilSettled,
  type PollResult,
} from "../../lib/jobs/poll";
import { isLanguageCode } from "../../lib/languages";
import { normalizeLink } from "../../lib/platform";
import { ACCEPTED_LABEL } from "../../lib/upload";
import { PartialNotice } from "../transcript/partial-notice";
import { TranscriptToolbar } from "../transcript/transcript-toolbar";
import { TranscriptView } from "../transcript/transcript-view";

import { LinkForm } from "./link-form";
import { FailurePanel, TimeoutPanel, WorkingPanel } from "./status-panels";
import { UploadBox } from "./upload-box";

/** A finished transcript on the page. */
interface Result {
  readonly jobId: string;
  readonly transcription: Transcription;
  readonly sourceUrl: string | null;
}

type Phase =
  | { readonly kind: "idle" }
  | { readonly kind: "submitting" }
  | { readonly kind: "uploading"; readonly fileName: string; readonly progress: number }
  | { readonly kind: "processing"; readonly jobId: string; readonly startedAt: number; readonly sourceUrl: string | null }
  /** `problem` says why continuing a partial transcript added nothing. `otherAddress` opens the job started in its place. */
  | (Result & { readonly kind: "completed"; readonly problem: string | null; readonly otherAddress?: string })
  | { readonly kind: "failed"; readonly view: FailureView; readonly sourceUrl: string | null }
  /** `previous` is the partial transcript the run was meant to continue. */
  | { readonly kind: "timeout"; readonly jobId: string; readonly sourceUrl: string | null; readonly previous: Result | null };

export interface TryClientProps {
  /** Link shown in the form on the first render. What happens on arrival is decided by the live address. */
  readonly initialUrl?: string;
  /** Overridable for tests; production uses the 3 s cadence from the product spec. */
  readonly pollIntervalMs?: number;
  readonly maxWaitMs?: number;
}

const JOB_ID_PATTERN = /^[A-Za-z0-9_-]{1,80}$/;

const OTHER_JOB =
  "This transcript could not be continued, so the link was started as a new one. This one may have expired, or it was made in another account.";

const NO_LONGER_STORED =
  "This transcript is no longer stored, or it belongs to another account, so it can't be continued. No credits were used. To start the link again from the beginning, use “Transcribe another link or file” below.";

const NETWORK_FAILURE: Failure = { status: 0, code: "network_error", message: "" };

function toPollResult(outcome: Outcome): PollResult<Transcription, Failure> {
  switch (outcome.kind) {
    case "processing":
      return { status: "pending" };
    case "completed":
      return { status: "done", value: outcome.transcription };
    case "error": {
      const transient = outcome.failure.status === 0 || outcome.failure.status >= 500;
      return { status: "failed", error: outcome.failure, transient };
    }
    default: {
      const unreachable: never = outcome;
      throw new Error(`Unhandled job outcome: ${String(unreachable)}`);
    }
  }
}

/**
 * Address-bar state: `url` keeps the link, `lang` the chosen language (the same link in another language is
 * another job), `job` lets a reload or a shared link resume the job.
 */
function addressFor(jobId: string | null, url: string | null, language: string): string {
  const params = new URLSearchParams();
  if (url !== null) params.set("url", url);
  if (url !== null && language !== "auto") params.set("lang", language);
  if (jobId !== null) params.set("job", jobId);
  const query = params.toString();
  return query === "" ? "/try" : `/try?${query}`;
}

/**
 * The phase after a run ended without a transcript. When the run was meant to continue a partial one, that
 * transcript stays on the page: the API keeps it, and nothing was charged.
 */
function failedPhase(failure: Failure, sourceUrl: string | null, previous: Result | null): Phase {
  const view = describeFailure(failure);
  if (previous === null) return { kind: "failed", view, sourceUrl };
  return { ...previous, kind: "completed", problem: `${view.message} ${view.nextStep}` };
}

function completedPhase(result: Result, previous: Result | null): Phase {
  const before = previous?.transcription.partial?.transcribed_seconds ?? 0;
  const now = result.transcription.partial?.transcribed_seconds ?? Number.POSITIVE_INFINITY;
  const unchanged = previous !== null && previous.jobId === result.jobId && now <= before;
  return {
    ...result,
    kind: "completed",
    problem: unchanged ? "Nothing could be added this time. The transcript is as it was, and no credits were used." : null,
  };
}

export function TryClient({
  initialUrl,
  pollIntervalMs = DEFAULT_POLL_INTERVAL_MS,
  maxWaitMs = DEFAULT_POLL_TIMEOUT_MS,
}: TryClientProps) {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [lastUrl, setLastUrl] = useState(initialUrl ?? "");
  const [now, setNow] = useState(0);

  const language = useRef("auto");
  const pollController = useRef<AbortController | null>(null);
  const runCounter = useRef(0);
  const autoStarted = useRef(false);
  const mounted = useRef(false);
  const flow = useRef<HTMLDivElement>(null);
  const continuing = useRef(false);

  const cancelPolling = useCallback(() => {
    pollController.current?.abort();
    pollController.current = null;
  }, []);

  const watchJob = useCallback(
    (jobId: string, sourceUrl: string | null, previous: Result | null = null): void => {
      cancelPolling();
      const controller = new AbortController();
      pollController.current = controller;
      const startedAt = Date.now();
      setNow(startedAt);
      setPhase({ kind: "processing", jobId, startedAt, sourceUrl });
      window.history.replaceState(window.history.state, "", addressFor(jobId, sourceUrl, language.current));

      const fail = (failure: Failure): void => setPhase(failedPhase(failure, sourceUrl, previous));

      pollUntilSettled<Transcription, Failure>({
        signal: controller.signal,
        intervalMs: pollIntervalMs,
        timeoutMs: maxWaitMs,
        check: async (signal) => toPollResult(await fetchJob(jobId, { signal })),
      })
        .then((outcome) => {
          if (controller.signal.aborted) return;
          pollController.current = null;
          switch (outcome.kind) {
            case "done":
              setPhase(completedPhase({ jobId, transcription: outcome.value, sourceUrl }, previous));
              return;
            case "failed":
              fail(outcome.error);
              return;
            case "unreachable":
              fail(NETWORK_FAILURE);
              return;
            case "timeout":
              setPhase({ kind: "timeout", jobId, sourceUrl, previous });
              return;
            case "aborted":
              return;
            default: {
              const unreachable: never = outcome;
              throw new Error(`Unhandled poll outcome: ${String(unreachable)}`);
            }
          }
        })
        .catch(() => {
          if (!controller.signal.aborted) fail(NETWORK_FAILURE);
        });
    },
    [cancelPolling, maxWaitMs, pollIntervalMs],
  );

  /** Applies the first response to a new job (from a link or an upload). */
  const applyStart = useCallback(
    (outcome: Outcome, sourceUrl: string | null, previous: Result | null = null) => {
      switch (outcome.kind) {
        case "completed":
          window.history.replaceState(window.history.state, "", addressFor(outcome.jobId, sourceUrl, language.current));
          setPhase(completedPhase({ jobId: outcome.jobId, transcription: outcome.transcription, sourceUrl }, previous));
          return;
        case "processing":
          watchJob(outcome.jobId, sourceUrl, previous);
          return;
        case "error":
          setPhase(failedPhase(outcome.failure, sourceUrl, previous));
          return;
        default: {
          const unreachable: never = outcome;
          throw new Error(`Unhandled start outcome: ${String(unreachable)}`);
        }
      }
    },
    [watchJob],
  );

  /** Starts a link. With `previous`, the same link is sent again to continue that partial transcript. */
  const startLink = useCallback(
    async (link: string, chosenLanguage: string, previous: Result | null = null) => {
      cancelPolling();
      const run = ++runCounter.current;
      continuing.current = previous !== null;
      setPhase({ kind: "submitting" });
      if (previous !== null) {
        // Without the stored job the same link would start from the beginning, at the full price.
        const stored = await fetchJob(previous.jobId);
        if (run !== runCounter.current || !mounted.current) return;
        if (stored.kind === "error") {
          const gone = stored.failure.status === 404;
          setPhase(gone ? { ...previous, kind: "completed", problem: NO_LONGER_STORED } : failedPhase(stored.failure, link, previous));
          return;
        }
      }
      const outcome = await createTranscription({ url: link, language: chosenLanguage });
      // After the person has left, the address belongs to another page.
      if (run !== runCounter.current || !mounted.current) return;
      if (previous !== null && outcome.kind !== "error" && outcome.jobId !== previous.jobId) {
        // The stored job is gone, or the caller is another one now, e.g. the session has ended. The new job may be shorter.
        setPhase({ ...previous, kind: "completed", problem: OTHER_JOB, otherAddress: addressFor(outcome.jobId, link, chosenLanguage) });
        return;
      }
      setLastUrl(link);
      language.current = chosenLanguage;
      applyStart(outcome, link, previous);
    },
    [applyStart, cancelPolling],
  );

  const startUpload = useCallback(
    async (file: File) => {
      cancelPolling();
      const run = ++runCounter.current;
      setPhase({ kind: "uploading", fileName: file.name, progress: 0 });
      let outcome: Outcome;
      try {
        outcome = await uploadFile(file, {
          onProgress: (fraction) => {
            if (run !== runCounter.current) return;
            setPhase((previous) => (previous.kind === "uploading" ? { ...previous, progress: fraction } : previous));
          },
        });
      } catch {
        outcome = { kind: "error", failure: NETWORK_FAILURE };
      }
      if (run !== runCounter.current || !mounted.current) return;
      applyStart(outcome, null);
    },
    [applyStart, cancelPolling],
  );

  const reset = useCallback(() => {
    runCounter.current += 1;
    continuing.current = false;
    cancelPolling();
    setLastUrl("");
    setPhase({ kind: "idle" });
    window.history.replaceState(window.history.state, "", addressFor(null, null, "auto"));
  }, [cancelPolling]);

  // Mount: resume the job in the address, or start a link handed over by the homepage form. The address is
  // read live: after Back, the router restores the props the page was first opened with, from before the
  // address had a job, and sending that link again could continue a partial transcript and use credits.
  // A link that did not come from that form is only filled in, for the person to start.
  // React StrictMode runs this effect twice in development. Polling is cancelled and restarted by
  // the cleanup, but the submit must run only once, so it is guarded by a ref.
  useEffect(() => {
    mounted.current = true;
    const params = new URLSearchParams(window.location.search);
    const rawUrl = params.get("url") ?? "";
    const link = normalizeLink(rawUrl);
    const chosen = params.get("lang") ?? "";
    const jobId = (params.get("job") ?? "").trim();
    setLastUrl(link ?? rawUrl);
    language.current = isLanguageCode(chosen) ? chosen : "auto";
    if (jobId !== "") {
      if (JOB_ID_PATTERN.test(jobId)) watchJob(jobId, link);
    } else if (link !== null && !autoStarted.current) {
      autoStarted.current = true;
      if (takeHandedLink() === link) void startLink(link, language.current);
    }
    return () => {
      mounted.current = false;
      cancelPolling();
    };
  }, []);

  // Continuing removes the button that was pressed. Focus follows to the panel that took its place, unless
  // the person has moved it elsewhere in the meantime.
  useEffect(() => {
    if (!continuing.current || document.activeElement !== document.body) return;
    flow.current?.querySelector<HTMLElement>('[tabindex="-1"]')?.focus();
  }, [phase.kind]);

  const processingStart = phase.kind === "processing" ? phase.startedAt : null;
  useEffect(() => {
    if (processingStart === null) return undefined;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [processingStart]);

  const elapsed =
    processingStart === null ? undefined : formatDuration(Math.max(0, Math.floor((now - processingStart) / 1000)));

  const linkForm = <LinkForm key={lastUrl} defaultUrl={lastUrl} onSubmit={(link, chosen) => void startLink(link, chosen)} />;

  /** Null when the API says nothing more can be had, or when no link is known (an upload). */
  function continuationOf(result: Result): (() => void) | null {
    const partial = result.transcription.partial ?? null;
    const link = result.sourceUrl ?? result.transcription.metadata.source_url ?? null;
    if (partial === null || !partial.can_continue || link === null) return null;
    return () => void startLink(link, partial.language ?? language.current, result);
  }

  function renderPhase() {
    switch (phase.kind) {
      case "idle":
        return (
          <>
            {linkForm}
            <section className="support" aria-labelledby="support-title">
              <h2 id="support-title" className="section-title-small">
                What works
              </h2>
              <dl className="support-list">
                <div>
                  <dt>Public video link</dt>
                  <dd>
                    MuteScroll reads a public video link when it can reach it. Other links get the one-time upload path.
                    Captions are used when the video has them.
                  </dd>
                </div>
                <div>
                  <dt>Audio or video file</dt>
                  <dd>
                    {ACCEPTED_LABEL} Voice notes and recordings come in as a file. If a file is too big, the message
                    shows the size limit.
                  </dd>
                </div>
              </dl>
            </section>
            <UploadBox
              heading="Or upload an audio or video file"
              description="Voice notes, interviews, meetings, podcasts, lectures. An audio file gets the same transcript as a video."
              onFile={(file) => void startUpload(file)}
            />
          </>
        );

      case "submitting":
        return <WorkingPanel title="Starting your transcript" detail="Checking the link and queuing the job." />;

      case "uploading":
        return (
          <WorkingPanel
            title="Uploading"
            detail={`Sending ${phase.fileName}. Keep this page open until the upload finishes.`}
            progress={phase.progress}
            progressLabel={`Uploading ${phase.fileName}`}
          />
        );

      case "processing":
        return (
          <WorkingPanel
            title="Transcribing"
            detail="For a link, the video's own captions are used when they exist. Otherwise, and for an uploaded file, the audio is sent for speech recognition. Automatic captions are used only if the audio of a link cannot be fetched."
            elapsed={elapsed}
          >
            <p className="panel-next">
              Longer recordings take longer. If you leave, this page&apos;s address resumes the same job.
            </p>
          </WorkingPanel>
        );

      case "completed":
        return (
          <section className="result" aria-label="Your transcript">
            <p className="result-status" role="status" tabIndex={-1}>
              {(phase.transcription.partial ?? null) === null ? "Transcript ready." : "Part of the transcript is ready."}
            </p>
            <PartialNotice
              transcription={phase.transcription}
              onContinue={continuationOf(phase)}
              problem={phase.problem}
              otherAddress={phase.otherAddress}
            />
            <TranscriptToolbar transcription={phase.transcription} jobId={phase.jobId} sourceUrl={phase.sourceUrl} />
            <TranscriptView transcription={phase.transcription} />
            <div className="result-footer">
              <p>
                Paste this into ChatGPT, Claude or Cursor and ask for a summary, a translation or the three strongest
                claims. Check any flagged words against the audio first.
              </p>
              <button type="button" className="btn btn-quiet" onClick={reset}>
                Transcribe another link or file
              </button>
            </div>
          </section>
        );

      case "failed": {
        const retryUrl = phase.sourceUrl;
        return (
          <>
            <FailurePanel
              view={phase.view}
              onRetry={retryUrl === null ? undefined : () => void startLink(retryUrl, language.current)}
            />
            {linkForm}
            <UploadBox
              heading={phase.view.offerUpload ? "Upload the file instead" : "Or upload an audio or video file"}
              description="Audio and video files go through the same pipeline and produce the same output. A failed job never uses credits."
              onFile={(file) => void startUpload(file)}
            />
          </>
        );
      }

      case "timeout": {
        const { jobId, sourceUrl, previous } = phase;
        return (
          <>
            <TimeoutPanel hasTranscript={previous !== null} onCheckAgain={() => watchJob(jobId, sourceUrl, previous)} />
            {previous === null ? null : <TranscriptView transcription={previous.transcription} />}
          </>
        );
      }

      default: {
        const unreachable: never = phase;
        throw new Error(`Unhandled phase: ${String(unreachable)}`);
      }
    }
  }

  return <div className="try-flow" ref={flow}>{renderPhase()}</div>;
}
