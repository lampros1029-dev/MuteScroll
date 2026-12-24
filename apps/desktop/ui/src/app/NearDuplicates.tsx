/**
 * "Looks like the same transcript" (plan 6.5), shared by Add transcripts and the import summary
 * dialog that drops and Ctrl+V get (UX3-01). Merge keeps the transcript already in the library
 * and folds the new copy into it (`import_merge_duplicate`); Keep both remembers the answer
 * (`import_keep_both`). Answers live in the library store, so a prompt answered in the dialog
 * does not come back on Add transcripts.
 *
 * Focus (UX3-05): a new question is scrolled into view, focused and announced; after an answer,
 * focus moves to the result line instead of falling to the page.
 */
import { useEffect, useRef } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { useAnnounce } from "@astryxdesign/core/hooks";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { fill, useCopy, type Copy } from "../copy";
import type { ImportItem, ImportOutcome, ImportReport } from "../ipc/bindings";
import { errorText, fileName, invokeOptional } from "../ipc/client";
import { outcomeLabel, useLibrary } from "./library";

/** How the person answered a near-duplicate question, by the new transcript's id. */
export type DuplicateAnswer = { ok: boolean; text: string; merged?: string; kept?: boolean };

/** The import check's status label for one file (plan 3.11 import QA list). */
export function qaLabel(item: ImportItem, copy: Copy, answer?: DuplicateAnswer): string {
  if (answer?.ok && answer.merged !== undefined) {
    return fill(copy.qaMerged, { title: answer.merged });
  }
  if (answer?.ok && answer.kept) {
    return copy.qaKeptBoth;
  }
  if (item.near_duplicate) {
    return fill(copy.qaNearDuplicate, { title: item.near_duplicate.title });
  }
  const labels: Record<ImportOutcome, string> = {
    added: copy.qaAdded,
    updated: item.upgraded ? copy.qaUpgraded : copy.qaUpdated,
    duplicate: copy.qaDuplicate,
    rejected: copy.qaRejected,
  };
  return labels[item.outcome];
}

/** Items that look like a transcript already in the library and still wait for an answer. */
export function pendingDuplicates(items: ImportItem[], answered: ReadonlySet<string>): ImportItem[] {
  return items.filter(
    (item) =>
      item.near_duplicate &&
      item.transcript &&
      item.outcome !== "rejected" &&
      item.near_duplicate.transcript_id !== item.transcript.id &&
      !answered.has(item.transcript.id),
  );
}

/** One row of an import list: what happened, in words (not only the dot's colour). */
export function importRow(item: ImportItem, copy: Copy, answers: Readonly<Record<string, DuplicateAnswer>>) {
  const answer = item.transcript ? answers[item.transcript.id] : undefined;
  const merged = answer?.ok && answer.merged !== undefined;
  const waiting = Boolean(item.near_duplicate) && !answer && item.outcome !== "rejected";
  const variant: "error" | "warning" | "success" = item.outcome === "rejected" ? "error" : waiting ? "warning" : "success";
  const description = merged
    ? fill(copy.qaMerged, { title: answer?.merged ?? "" })
    : waiting
      ? `${outcomeLabel(item, copy)} · ${qaLabel(item, copy)}`
      : answer?.kept
        ? `${outcomeLabel(item, copy)} · ${copy.qaKeptBoth}`
        : outcomeLabel(item, copy);
  return { variant, description, label: qaLabel(item, copy, answer) };
}

/** Report counts once merges are answered: a merged copy updated the transcript already there. */
export function answeredCounts(report: ImportReport, answers: Readonly<Record<string, DuplicateAnswer>>) {
  const counts = { added: 0, updated: 0, duplicate: 0, rejected: 0 };
  for (const item of report.items) {
    const answer = item.transcript ? answers[item.transcript.id] : undefined;
    if (answer?.ok && answer.merged !== undefined && item.outcome === "added") {
      counts.updated += 1;
    } else {
      counts[item.outcome] += 1;
    }
  }
  return counts;
}

export function NearDuplicates({ items }: { items: ImportItem[] }) {
  const copy = useCopy();
  const { refresh, duplicateAnswers, answerDuplicate } = useLibrary();
  const announce = useAnnounce();
  const answered = new Set(Object.keys(duplicateAnswers));
  const waiting = pendingDuplicates(items, answered);
  const notes = items
    .map((item) => (item.transcript ? { id: item.transcript.id, answer: duplicateAnswers[item.transcript.id] } : null))
    .filter((note): note is { id: string; answer: DuplicateAnswer } => Boolean(note?.answer));
  const firstPrompt = useRef<HTMLDivElement>(null);
  const lastNote = useRef<HTMLDivElement>(null);
  const shownFor = useRef<string>("");
  const answeredNow = useRef(false);
  const waitingKey = waiting.map((item) => item.transcript?.id ?? item.file).join("|");

  // A new question: into view, focused (Tab goes on to Merge), and read out.
  useEffect(() => {
    if (!waitingKey || waitingKey === shownFor.current) {
      return;
    }
    shownFor.current = waitingKey;
    const first = waiting[0];
    firstPrompt.current?.scrollIntoView({ block: "nearest" });
    firstPrompt.current?.focus({ preventScroll: true });
    if (first) {
      announce(
        `${copy.dupTitle}. ${fill(copy.dupBody, {
          file: first.transcript?.title ?? fileName(first.file),
          title: first.near_duplicate?.title ?? "",
        })}`,
      );
    }
  }, [waitingKey, waiting, announce, copy]);

  // After an answer the focused button is gone: focus the result line.
  useEffect(() => {
    if (answeredNow.current) {
      answeredNow.current = false;
      lastNote.current?.scrollIntoView({ block: "nearest" });
      lastNote.current?.focus({ preventScroll: true });
    }
  }, [notes.length]);

  function done(id: string, answer: DuplicateAnswer) {
    answeredNow.current = true;
    answerDuplicate(id, answer);
    announce(answer.text, answer.ok ? "polite" : "assertive");
  }

  async function merge(item: ImportItem) {
    const twin = item.near_duplicate;
    const fresh = item.transcript;
    if (!twin || !fresh) {
      return;
    }
    try {
      await invokeOptional("import_merge_duplicate", { keep: twin.transcript_id, drop: fresh.id });
      done(fresh.id, { ok: true, text: fill(copy.dupMerged, { title: twin.title }), merged: twin.title });
      await refresh();
    } catch (error) {
      done(fresh.id, { ok: false, text: errorText(error) || copy.k_libraryError_other });
    }
  }

  async function keepBoth(item: ImportItem) {
    const twin = item.near_duplicate;
    const fresh = item.transcript;
    if (!twin || !fresh) {
      return;
    }
    try {
      await invokeOptional("import_keep_both", { transcript_id: fresh.id, other_id: twin.transcript_id });
      done(fresh.id, { ok: true, text: copy.dupKept, kept: true });
    } catch (error) {
      done(fresh.id, { ok: false, text: errorText(error) || copy.k_libraryError_other });
    }
  }

  if (waiting.length === 0 && notes.length === 0) {
    return null;
  }
  return (
    <VStack gap={3}>
      {waiting.map((item, index) => (
        <Banner
          key={item.transcript?.id ?? item.file}
          ref={index === 0 ? firstPrompt : undefined}
          tabIndex={-1}
          status="warning"
          title={copy.dupTitle}
          description={fill(copy.dupBody, {
            file: item.transcript?.title ?? fileName(item.file),
            title: item.near_duplicate?.title ?? "",
          })}
          endContent={
            <HStack gap={2}>
              <Button label={copy.dupMerge} variant="primary" onClick={() => void merge(item)} />
              <Button label={copy.dupKeepBoth} variant="secondary" onClick={() => void keepBoth(item)} />
            </HStack>
          }
        />
      ))}
      {notes.map((note, index) => (
        <Banner
          key={note.id}
          ref={index === notes.length - 1 ? lastNote : undefined}
          tabIndex={-1}
          status={note.answer.ok ? "success" : "error"}
          title={note.answer.text}
        />
      ))}
    </VStack>
  );
}
