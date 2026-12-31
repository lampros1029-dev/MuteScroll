import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Tooltip } from "@astryxdesign/core/Tooltip";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import { useCopy, useLanguage, type Copy } from "../../copy";
import type { Segment, Transcript } from "../../ipc/bindings";
import { msFromStamp, sourceLink, toSegments, toTranscript } from "../../ipc/adapters";
import { invokeCommand, openExternal } from "../../ipc/client";
import { languageLabel } from "../../languages";
import { useLibrary } from "../library";
import { formatStamp } from "../time";

type ReaderProps = {
  transcriptId: string;
  title: string;
  openAt: string | null;
  onBack: () => void;
  onAsk: () => void;
};

const COPIED_MS = 2200;

/** Copy and export control: accent fill on hover and focus, inline "Copied" for 2.2 s. */
export function CopyButton({
  label,
  text,
  size,
}: {
  label: string;
  text: string | (() => string | Promise<string>);
  size?: "lg";
}) {
  const copy = useCopy();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) {
      return;
    }
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <>
      <Button
        label={copied ? copy.helpCopied : label}
        variant="secondary"
        size={size}
        className="ms-copy-action"
        onClick={() => {
          void Promise.resolve(typeof text === "function" ? text() : text)
            .then((value) => navigator.clipboard.writeText(value))
            .then(() => setCopied(true))
            .catch(() => setCopied(false));
        }}
      />
      <VisuallyHidden role="status" aria-live="polite">
        {copied ? copy.helpCopied : ""}
      </VisuallyHidden>
    </>
  );
}

/**
 * "Open source" for a passage. The core opens https links whose host it can seek; when it
 * refuses one, the link is shown with a Copy button instead of failing silently.
 */
export function OpenSourceButton({ label, url }: { label: string; url: string }) {
  const copy = useCopy();
  const [refused, setRefused] = useState(false);
  return (
    <>
      <Button
        label={label}
        variant="secondary"
        onClick={() => {
          void openExternal(url).then((reason) => setRefused(reason !== null));
        }}
      />
      {refused ? (
        <HStack gap={2} vAlign="center" wrap="wrap">
          <Text color="secondary">{copy.openFailed}</Text>
          <CopyButton label={copy.copyLink} text={url} />
        </HStack>
      ) : null}
    </>
  );
}

type Citable = {
  text: string;
  timestamp: string;
  start_ms?: number | null;
  deep_link?: string | null;
  source_url?: string | null;
};

/** One quoted line with its title, timestamp and source link, for pasting elsewhere. */
export function citedPassage(item: Citable, title: string, copy: Copy): string {
  const link = sourceLink(item);
  const stamp = item.timestamp ? ` @ ${item.timestamp}` : "";
  return `“${item.text}”\n— ${title}${stamp}${link ? `\n${link}` : ""}\n${copy.copyFooter}`;
}

/** The export's method as a plain label (never a platform name). */
export function methodLabel(method: string, copy: Copy): string {
  switch (method) {
    case "captions":
      return copy.methodCaptions;
    case "captions_auto":
      return copy.methodCaptionsAuto;
    case "asr":
      return copy.methodAsr;
    default:
      return method;
  }
}

/** Index of the segment that was being said at `ms`: the last one that starts at or before it. */
export function segmentAt(segments: Segment[], ms: number | null): number {
  if (ms == null) {
    return -1;
  }
  let found = -1;
  for (let index = 0; index < segments.length; index += 1) {
    const start = segments[index].start_ms;
    if (start == null) {
      continue;
    }
    if (start <= ms) {
      found = index;
    } else {
      break;
    }
  }
  return found;
}

/** A place in a transcript: a second for timed lines, a paragraph index for untimed ones. */
export type ReaderFocus = { ms: number | null; idx: number | null };

/** `12:34` or `[12:34]` opens at that second; `¶ 3, no timestamp` opens paragraph 3. */
export function focusFromStamp(stamp: string | null | undefined): ReaderFocus {
  const ms = msFromStamp(stamp);
  if (ms != null) {
    return { ms, idx: null };
  }
  const paragraph = stamp ? /¶\s*(\d+)/.exec(stamp) : null;
  return { ms: null, idx: paragraph ? Number(paragraph[1]) - 1 : null };
}

/** Row to highlight for a focus: the line said at that second, or the paragraph asked for. */
export function focusIndex(segments: Segment[], focus: ReaderFocus): number {
  if (focus.ms != null) {
    return segmentAt(segments, focus.ms);
  }
  if (focus.idx != null) {
    const byIdx = segments.findIndex((segment) => segment.idx === focus.idx);
    return byIdx >= 0 ? byIdx : focus.idx < segments.length ? focus.idx : -1;
  }
  return -1;
}

/** Splits a line into plain parts and uncertain-word parts. Display text is never changed. */
export function markUncertain(text: string, spans: { text: string }[]): Array<{ text: string; uncertain: boolean }> {
  const words = spans.map((span) => span.text.trim()).filter(Boolean);
  if (words.length === 0) {
    return [{ text, uncertain: false }];
  }
  const escaped = words.map((word) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const pattern = new RegExp(`(${escaped.join("|")})`, "g");
  return text
    .split(pattern)
    .filter((part) => part.length > 0)
    .map((part) => ({ text: part, uncertain: words.includes(part) }));
}

function LineText({ segment, copy }: { segment: Segment; copy: Copy }) {
  const parts = markUncertain(segment.text, segment.uncertain ?? []);
  const nodes: ReactNode[] = parts.map((part, index) =>
    part.uncertain ? (
      <Tooltip key={index} content={copy.readerUncertain} hasHoverIndication>
        <Text as="span" color="accent">
          {part.text}
          <VisuallyHidden> ({copy.readerUncertainShort})</VisuallyHidden>
        </Text>
      </Tooltip>
    ) : (
      <Fragment key={index}>{part.text}</Fragment>
    ),
  );
  return <Text as="span">{nodes}</Text>;
}

export function Reader({ transcriptId, title, openAt, onBack, onAsk }: ReaderProps) {
  const copy = useCopy();
  const uiLanguage = useLanguage();
  const { titleOf, refresh, setAskScope } = useLibrary();
  const [segments, setSegments] = useState<Segment[]>([]);
  const [meta, setMeta] = useState<Transcript | null>(null);
  const [focus, setFocus] = useState<ReaderFocus>(() => focusFromStamp(openAt));
  const focusMs = focus.ms;
  const [draftTitle, setDraftTitle] = useState("");
  const [editing, setEditing] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const rows = useRef<Map<number, HTMLLIElement>>(new Map());

  useEffect(() => {
    setFocus(focusFromStamp(openAt));
  }, [openAt]);

  useEffect(() => {
    setLoaded(false);
    void invokeCommand<unknown>("transcript_read", { id: transcriptId })
      .then((raw) => setSegments(toSegments(raw)))
      .catch(() => setSegments([]))
      .finally(() => setLoaded(true));
    void invokeCommand<unknown>("transcript_get", { id: transcriptId })
      .then((raw) => setMeta(toTranscript(raw)))
      .catch(() => setMeta(null));
  }, [transcriptId]);

  const current = useMemo(() => focusIndex(segments, focus), [segments, focus]);

  useEffect(() => {
    if (current < 0) {
      return;
    }
    const node = rows.current.get(current);
    node?.scrollIntoView?.({ block: "center" });
  }, [current]);

  const shownTitle = meta?.id === transcriptId && meta.title ? meta.title : title || titleOf(transcriptId) || copy.readerTitle;
  const needsTitle = meta?.status === "needs_title";
  const sourceUrl = meta?.source_url ?? null;

  function allText(): string {
    const lines = segments.map((segment) => {
      const speaker = segment.speaker ? `${segment.speaker}: ` : "";
      const stamp = segment.start_ms == null ? "" : `[${formatStamp(segment.start_ms)}] `;
      return `${stamp}${speaker}${segment.text}`;
    });
    return `${shownTitle}\n\n${lines.join("\n")}\n\n${copy.copyFooter}`;
  }

  function currentPassage(): string {
    const segment = segments[current];
    if (!segment) {
      return allText();
    }
    return citedPassage(
      {
        text: segment.text,
        timestamp: segment.start_ms == null ? `¶ ${segment.idx + 1}` : formatStamp(segment.start_ms),
        start_ms: segment.start_ms,
        source_url: sourceUrl,
      },
      shownTitle,
      copy,
    );
  }

  return (
    <VStack gap={5}>
      <Heading level={1}>{shownTitle}</Heading>
      {focusMs != null ? (
        <Text as="p" color="secondary">
          {copy.openAt} {formatStamp(focusMs)}
        </Text>
      ) : focus.idx != null && current >= 0 ? (
        <Text as="p" color="secondary">
          ¶ {focus.idx + 1} · {copy.readerNoStamp}
        </Text>
      ) : null}
      {meta ? (
        <MetadataList orientation="horizontal">
          {meta.creator ? <MetadataListItem label={copy.readerCreator}>{meta.creator}</MetadataListItem> : null}
          {meta.language ? (
            <MetadataListItem label={copy.readerLanguage}>
              {languageLabel(meta.language, uiLanguage)}
            </MetadataListItem>
          ) : null}
          {meta.duration_ms ? (
            <MetadataListItem label={copy.readerDuration}>{formatStamp(meta.duration_ms)}</MetadataListItem>
          ) : null}
          {meta.method ? (
            <MetadataListItem label={copy.readerMethod}>{methodLabel(meta.method, copy)}</MetadataListItem>
          ) : null}
        </MetadataList>
      ) : null}
      {needsTitle || editing ? (
        <HStack gap={3} vAlign="end" wrap="wrap">
          <TextInput label={copy.readerTitleLabel} value={draftTitle} onChange={setDraftTitle} />
          <Button
            label={copy.readerTitleSave}
            variant="primary"
            size="lg"
            isDisabled={!draftTitle.trim()}
            onClick={() => {
              void invokeCommand<unknown>("transcript_update_meta", { id: transcriptId, title: draftTitle.trim() }).then(
                (raw) => {
                  const next = toTranscript(raw);
                  setMeta((existing) => (next ? next : existing ? { ...existing, title: draftTitle.trim() } : existing));
                  setEditing(false);
                  void refresh();
                },
              );
            }}
          />
        </HStack>
      ) : null}
      {meta?.injection_flag ? <Banner status="warning" title={copy.readerInjection} /> : null}
      <HStack gap={3} wrap="wrap">
        <Button label={copy.readerBack} variant="secondary" size="lg" onClick={onBack} />
        <Button
          label={copy.readerAsk}
          variant="primary"
          size="lg"
          onClick={() => {
            setAskScope({ transcriptId, title: shownTitle, summary: false });
            onAsk();
          }}
        />
        <Button
          label={copy.readerSummarize}
          variant="secondary"
          size="lg"
          onClick={() => {
            setAskScope({ transcriptId, title: shownTitle, summary: true });
            onAsk();
          }}
        />
        <CopyButton label={copy.readerCopy} text={currentPassage} size="lg" />
        <CopyButton label={copy.readerCopyAll} text={allText} size="lg" />
        {!editing && !needsTitle ? (
          <Button
            label={copy.readerRename}
            variant="secondary"
            size="lg"
            onClick={() => {
              setDraftTitle(shownTitle);
              setEditing(true);
            }}
          />
        ) : null}
        <Button label={copy.readerDelete} variant="secondary" size="lg" onClick={() => setConfirmDelete(true)} />
      </HStack>
      {loaded && segments.length === 0 ? (
        <EmptyState title={copy.readerEmpty} headingLevel={2} />
      ) : (
        <List hasDividers>
          {segments.map((segment, index) => {
            const timed = segment.start_ms != null;
            const stamp = timed ? formatStamp(segment.start_ms) : `¶ ${segment.idx + 1}`;
            const isCurrent = index === current;
            const link = timed ? sourceLink({ source_url: sourceUrl, start_ms: segment.start_ms }) : null;
            return (
              <ListItem
                key={`${segment.idx}-${index}`}
                ref={(node: HTMLLIElement | null) => {
                  if (node) {
                    rows.current.set(index, node);
                  } else {
                    rows.current.delete(index);
                  }
                }}
                isSelected={isCurrent}
                startContent={<Text type="code">{timed ? stamp : copy.readerNoStamp}</Text>}
                label={<LineText segment={segment} copy={copy} />}
                description={segment.speaker ?? undefined}
                endContent={
                  timed ? (
                    <HStack gap={2}>
                      <Button
                        label={`${copy.openAt} ${stamp}`}
                        variant={isCurrent ? "primary" : "secondary"}
                        onClick={() => setFocus({ ms: segment.start_ms, idx: null })}
                      />
                      {link ? <OpenSourceButton label={copy.readerOpenSource} url={link} /> : null}
                    </HStack>
                  ) : (
                    <Button
                      label={copy.readerShowLine}
                      variant={isCurrent ? "primary" : "secondary"}
                      onClick={() => setFocus({ ms: null, idx: segment.idx })}
                    />
                  )
                }
              />
            );
          })}
        </List>
      )}
      <Text as="p" color="secondary">
        {copy.helpCiteBody} {copy.readerFlagsNote}
      </Text>
      <AlertDialog
        isOpen={confirmDelete}
        onOpenChange={setConfirmDelete}
        title={copy.readerDeleteTitle}
        description={copy.readerDeleteBody}
        actionLabel={copy.readerDelete}
        actionVariant="destructive"
        cancelLabel={copy.connectCancel}
        onAction={() => {
          void invokeCommand("transcript_delete", { id: transcriptId }).then(() => {
            setConfirmDelete(false);
            void refresh();
            onBack();
          });
        }}
      />
    </VStack>
  );
}
