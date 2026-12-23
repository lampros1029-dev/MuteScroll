import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Citation } from "@astryxdesign/core/Citation";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { copy } from "../../copy/en";
import type { AnswerEvent, Citation as Cite } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { useLibrary } from "../library";

type AskProps = {
  onOpen: (id: string, timestamp?: string) => void;
};

type ChatTurn = {
  question: string;
  answer: string;
};

function parseCitation(event: AnswerEvent): Cite | null {
  if (event.kind !== "citation" || !event.text) {
    return null;
  }
  try {
    const parsed = JSON.parse(event.text) as Partial<Cite>;
    if (
      typeof parsed.transcript_id === "string" &&
      typeof parsed.timestamp === "string" &&
      typeof parsed.text === "string"
    ) {
      return {
        transcript_id: parsed.transcript_id,
        timestamp: parsed.timestamp,
        text: parsed.text,
      };
    }
  } catch {
    return null;
  }
  return null;
}

export function Ask({ onOpen }: AskProps) {
  const { hasTranscripts } = useLibrary();
  const [question, setQuestion] = useState("");
  const [answer, setAnswer] = useState<string | null>(null);
  const [label, setLabel] = useState<string | null>(null);
  const [citations, setCitations] = useState<Cite[]>([]);
  const [busy, setBusy] = useState(false);
  const [starters, setStarters] = useState<string[]>([]);
  const [history, setHistory] = useState<ChatTurn[]>([]);
  const [exported, setExported] = useState(false);

  useEffect(() => {
    void invokeCommand<Array<{ starters?: string[] }>>("chatbot_list").then((items) => {
      setStarters(items[0]?.starters ?? []);
    });
    void invokeCommand<Array<ChatTurn | string>>("chat_list").then((items) => {
      if (!Array.isArray(items)) {
        return;
      }
      setHistory(
        items.map((item) =>
          typeof item === "string" ? { question: item, answer: item } : item,
        ),
      );
    });
  }, []);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key !== "Enter" || event.shiftKey) {
        return;
      }
      const target = event.target;
      if (!(target instanceof HTMLTextAreaElement)) {
        return;
      }
      if (target.getAttribute("aria-label") !== copy.askLabel && target.labels?.[0]?.textContent !== copy.askLabel) {
        const labelled = target.closest("label")?.textContent ?? "";
        if (!labelled.includes(copy.askLabel) && target.placeholder !== copy.askLabel) {
          return;
        }
      }
      event.preventDefault();
      void ask();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  async function ask() {
    if (!hasTranscripts || !question.trim() || busy) {
      return;
    }
    setBusy(true);
    setExported(false);
    try {
      const events = await invokeCommand<AnswerEvent[]>("chat_ask", { question });
      const last = [...events].reverse().find((event) => event.kind === "answer");
      const chip = events.find((event) => event.kind === "label");
      const summary = /summar/i.test(question);
      const nextAnswer = last?.text ?? copy.askReady;
      setAnswer(nextAnswer);
      setLabel(chip?.text ?? (summary ? copy.askSummary : copy.askAi));
      setCitations(events.map(parseCitation).filter((item): item is Cite => item !== null));
      const listed = await invokeCommand<Array<ChatTurn | string>>("chat_list");
      setHistory(
        Array.isArray(listed)
          ? listed.map((item) => (typeof item === "string" ? { question: item, answer: item } : item))
          : [],
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.askTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.askBody}
      </Text>
      {hasTranscripts && starters.length > 0 ? (
        <List header={copy.askStarters} hasDividers>
          {starters.map((item) => (
            <ListItem key={item} label={item} onClick={() => setQuestion(item)} />
          ))}
        </List>
      ) : null}
      {hasTranscripts ? (
        <>
          <TextArea
            label={copy.askLabel}
            value={question}
            placeholder={copy.askLabel}
            rows={3}
            width="100%"
            onChange={setQuestion}
          />
          <Text as="p" color="secondary">
            {copy.askEnter}
          </Text>
          <HStack gap={3} wrap="wrap">
            <Button
              label={copy.askAction}
              variant="primary"
              size="lg"
              isLoading={busy}
              isDisabled={!question.trim()}
              onClick={() => {
                void ask();
              }}
            />
            {busy ? (
              <Button
                label={copy.askStop}
                variant="secondary"
                size="lg"
                onClick={() => {
                  void invokeCommand("chat_stop").then(() => setBusy(false));
                }}
              />
            ) : null}
          </HStack>
        </>
      ) : null}
      {answer ? (
        <VStack gap={4}>
          <Text as="p">{answer}</Text>
          {answer === copy.askRefusal ? (
            <Text as="p" color="secondary">
              {copy.askLow}
            </Text>
          ) : null}
          {label ? (
            <Text as="p" color="secondary">
              {label}
            </Text>
          ) : null}
          {citations.length > 0 ? (
            <VStack gap={3}>
              <Heading level={2}>{copy.askSources}</Heading>
              <HStack gap={2} wrap="wrap">
                {citations.map((citation, index) => (
                  <Citation
                    key={`${citation.transcript_id}-${citation.timestamp}-${index}`}
                    number={index + 1}
                    source={{ title: `${copy.openAt} ${citation.timestamp}` }}
                  />
                ))}
              </HStack>
              <List hasDividers>
                {citations.map((citation) => (
                  <ListItem
                    key={`${citation.transcript_id}-${citation.timestamp}`}
                    label={citation.text}
                    description={`${copy.openAt} ${citation.timestamp}`}
                    onClick={() => onOpen(citation.transcript_id, citation.timestamp)}
                  />
                ))}
              </List>
            </VStack>
          ) : null}
          <HStack gap={3} wrap="wrap">
            <Button
              label={copy.askExport}
              variant="secondary"
              size="lg"
              className="ms-copy-action"
              onClick={() => {
                void invokeCommand("chat_export").then(() => setExported(true));
              }}
            />
            <Button
              label={copy.askClear}
              variant="secondary"
              size="lg"
              onClick={() => {
                void invokeCommand("chat_delete").then(() => {
                  setAnswer(null);
                  setCitations([]);
                  setHistory([]);
                  setExported(false);
                });
              }}
            />
          </HStack>
          {exported ? <Text as="p">{copy.askExported}</Text> : null}
        </VStack>
      ) : (
        <EmptyState
          title={hasTranscripts ? copy.askReady : copy.askIdle}
          description={hasTranscripts ? copy.askBody : copy.addFootnote}
          headingLevel={2}
        />
      )}
      {history.length > 0 ? (
        <List header={copy.askHistory} hasDividers>
          {history.map((turn) => (
            <ListItem
              key={`${turn.question}-${turn.answer}`}
              label={turn.question}
              description={turn.answer}
              onClick={() => setQuestion(turn.question)}
            />
          ))}
        </List>
      ) : null}
    </VStack>
  );
}
