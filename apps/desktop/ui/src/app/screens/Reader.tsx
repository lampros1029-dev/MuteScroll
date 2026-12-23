import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { Segment } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { formatStamp, stampKey } from "../time";

type ReaderProps = {
  transcriptId: string;
  title: string;
  openAt: string | null;
  onBack: () => void;
  onAsk: () => void;
};

function hasUncertain(text: string): boolean {
  return text.includes("⟨?");
}

export function Reader({ transcriptId, title, openAt, onBack, onAsk }: ReaderProps) {
  const [segments, setSegments] = useState<Segment[]>([]);
  const [copied, setCopied] = useState(false);
  const [focusStamp, setFocusStamp] = useState<string | null>(openAt);
  const wanted = focusStamp ? stampKey(focusStamp) : null;

  useEffect(() => {
    setFocusStamp(openAt);
  }, [openAt]);

  useEffect(() => {
    void invokeCommand<Segment[]>("transcript_read", { id: transcriptId }).then(setSegments);
  }, [transcriptId]);

  return (
    <VStack gap={5}>
      <Heading level={1}>{title || copy.readerTitle}</Heading>
      {wanted ? (
        <Text as="p" color="secondary">
          {copy.openAt} {wanted}
        </Text>
      ) : null}
      <HStack gap={3} wrap="wrap">
        <Button label={copy.readerBack} variant="secondary" size="lg" onClick={onBack} />
        <Button label={copy.readerAsk} variant="primary" size="lg" onClick={onAsk} />
        <Button
          label={copied ? copy.helpCopied : copy.readerCopy}
          variant="secondary"
          size="lg"
          className="ms-copy-action"
          onClick={() => {
            const text = segments
              .map((segment) => {
                const speaker = segment.speaker ?? "Speaker 1";
                return `[${formatStamp(segment.start_ms)}] ${speaker}: ${segment.text}`;
              })
              .join("\n");
            void navigator.clipboard.writeText(text).then(() => setCopied(true));
          }}
        />
      </HStack>
      {segments.length === 0 ? (
        <EmptyState title={copy.readerEmpty} headingLevel={2} />
      ) : (
        <List hasDividers>
          {segments.map((segment) => {
            const stamp = formatStamp(segment.start_ms);
            const shown = segment.start_ms == null ? stamp : `[${stamp}]`;
            const current = wanted != null && stampKey(stamp) === wanted;
            const speaker = segment.speaker ?? "Speaker 1";
            const uncertain = hasUncertain(segment.text);
            return (
              <ListItem
                key={segment.idx}
                label={segment.text}
                description={
                  current
                    ? `${copy.openAt} ${stamp} · ${speaker}`
                    : `${shown} · ${speaker}${uncertain ? ` · ${copy.readerUncertain}` : ""}`
                }
                endContent={
                  segment.start_ms == null ? (
                    <Text color="secondary">{copy.readerShowLine}</Text>
                  ) : (
                    <Button
                      label={`${copy.openAt} ${stamp}`}
                      variant={current ? "primary" : "secondary"}
                      size="lg"
                      onClick={() => setFocusStamp(stamp)}
                    />
                  )
                }
              />
            );
          })}
        </List>
      )}
      <Text as="p" color="secondary">
        {copy.helpCiteBody}
      </Text>
    </VStack>
  );
}
