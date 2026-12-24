import Link from "next/link";

import type { PartialCoverage, PartialLimit, Transcription } from "../../lib/api/types";
import { formatDuration } from "../../lib/format";
import { PLANS_PATH } from "../../lib/site";
import { coverageLabel, recordingSeconds } from "../../lib/transcript/view-model";
import { LinkifiedText } from "../linkified-text";

interface PartialNoticeProps {
  readonly transcription: Transcription;
  /** Sends the same link again. Null when there is nothing to continue, or no link to continue with. */
  readonly onContinue: (() => void) | null;
  /** Why the last attempt to continue added nothing. */
  readonly problem: string | null;
  /** Opens the transcript that was started instead of continuing this one. */
  readonly otherAddress?: string | undefined;
}

/** Above a transcript that stops before the recording does: how far it goes, why, and what can be done. */
export function PartialNotice({ transcription, onContinue, problem, otherAddress }: PartialNoticeProps) {
  const partial = transcription.partial ?? null;
  if (partial === null) return null;
  const total = recordingSeconds(transcription);
  const isUpload = transcription.metadata.platform === "upload";
  return (
    <section className="partial" aria-labelledby="partial-title">
      <h2 id="partial-title" className="partial-title">
        This transcript covers the {coverageLabel(partial, total)}
        {total === null ? " of a longer recording" : ""}.
      </h2>
      {onContinue === null ? (
        <p>
          {limitReason(partial.limited_by)}{" "}
          {isUpload
            ? "An uploaded file can't be continued: to go further with more credits or a longer limit, upload it again. "
            : "If your plan or credits have changed since then, send the link again. "}
          <Link href={PLANS_PATH}>See plans and limits</Link>
        </p>
      ) : (
        <p>{limitReason(partial.limited_by)} You can go further now. Only the part that is added uses credits.</p>
      )}
      {problem === null ? null : (
        <p className="partial-problem" role="alert">
          <LinkifiedText text={problem} />
          {otherAddress === undefined ? null : (
            <>
              {" "}
              {/* A full load: the page reads the job from its address only when it opens. */}
              <a href={otherAddress}>Open the new transcript</a>
            </>
          )}
        </p>
      )}
      {onContinue === null ? null : (
        <button type="button" className="btn btn-primary" onClick={onContinue}>
          Continue this transcript
        </button>
      )}
    </section>
  );
}

/** About the run that made it: the reader's plan or account may be another one by now. */
function limitReason(limit: PartialLimit): string {
  switch (limit) {
    case "length":
      return "A length limit applied when it was made.";
    case "credits":
      return "It goes as far as the credits allowed when it was made.";
    default: {
      const unreachable: never = limit;
      throw new Error(`Unhandled partial limit: ${String(unreachable)}`);
    }
  }
}

/** After the last line, so the end of the text is not read as the end of the recording. */
export function PartialEnd({ partial, total }: { readonly partial: PartialCoverage; readonly total: number | null }) {
  return (
    <p className="transcript-end">
      This transcript ends at {formatDuration(partial.transcribed_seconds)}. The recording goes on
      {total === null ? "" : ` to ${formatDuration(total)}`}.
    </p>
  );
}
