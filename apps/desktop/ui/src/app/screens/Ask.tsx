import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { ChatMessage, ChatMessageBubble, ChatMessageList, ChatSystemMessage } from "@astryxdesign/core/Chat";
import { Collapsible } from "@astryxdesign/core/Collapsible";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { Link } from "@astryxdesign/core/Link";
import { List, ListItem } from "@astryxdesign/core/List";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { Selector } from "@astryxdesign/core/Selector";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import { fill, useCopy, type Copy } from "../../copy";
import type {
  AnswerBadge,
  ChatbotProfile,
  ChatDone,
  ChatTurn,
  Citation,
  ComponentState,
  Transcript,
} from "../../ipc/bindings";
import { EVENTS } from "../../ipc/bindings";
import {
  doneFromEvents,
  isAnswerEventList,
  sourceLink,
  toChatbots,
  toChatStatus,
  toChatTurns,
  toConversation,
  toDelta,
  toDone,
  toPathResult,
  toProgress,
  toSources,
} from "../../ipc/adapters";
import { errorText, invokeCommand, invokeOptional, listenEvent, type Unlisten } from "../../ipc/client";
import { useLibrary } from "../library";
import { DEFAULT_CHATBOT } from "./Chatbot";
import { citedPassage, CopyButton, OpenSourceButton } from "./Reader";

type AskProps = {
  onOpen: (id: string, timestamp?: string) => void;
};

type TurnStatus = "streaming" | "done" | "error";

export type Turn = {
  key: string;
  question: string;
  answer: string;
  citations: Citation[];
  label: string | null;
  confidence: string | null;
  refused: boolean;
  stopped: boolean;
  summary: boolean;
  flags: string[];
  status: TurnStatus;
  error: string | null;
  progress: { done: number; total: number } | null;
  closest: Citation[];
  /** The core's outcome: `answered`, `refused`, `stopped`, `timeout`, `no_model`, `pick_transcript`, `empty`, `failed`. */
  outcome?: string | null;
  badges?: AnswerBadge[];
  candidates?: Transcript[];
  /** Plain status line while waiting ("Waiting for the previous answer to finish."). */
  note?: string | null;
  lowConfidence?: boolean;
  conversationId?: string | null;
};

const ALL = "all";
const STOP_GRACE_MS = 2000;

function makeId(): string {
  try {
    return crypto.randomUUID();
  } catch {
    return `ask-${Date.now()}-${Math.random().toString(16).slice(2)}`;
  }
}

function newTurn(key: string, question: string, summary: boolean): Turn {
  return {
    key,
    question,
    answer: "",
    citations: [],
    label: null,
    confidence: null,
    refused: false,
    stopped: false,
    summary,
    flags: [],
    status: "streaming",
    error: null,
    progress: null,
    closest: [],
  };
}

/** True when the answer says the transcripts do not cover the question. */
export function isRefusal(answer: string, copy: Copy): boolean {
  const text = answer.trim().toLowerCase();
  return text.startsWith(copy.askRefusal.toLowerCase().replace(/\.$/, "")) || /not found in your transcripts/i.test(text);
}

/** Splits answer text into lines and `[n]` citation markers. */
export function answerParts(answer: string): Array<Array<{ text: string; n: number | null }>> {
  return answer
    .split(/\n+/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) =>
      line
        .split(/(\[\d+\])/)
        .filter((part) => part.length > 0)
        .map((part) => {
          const match = /^\[(\d+)\]$/.exec(part);
          return { text: part, n: match ? Number(match[1]) : null };
        }),
    );
}

function citationFor(citations: Citation[], n: number): Citation | undefined {
  return citations.find((item) => item.n === n) ?? citations[n - 1];
}

export function citationLabel(citation: Citation, title: string): string {
  return `[${citation.n ?? 1}] ${title}${citation.timestamp ? ` @ ${citation.timestamp}` : ""}`;
}

/** The finished answer with its AI label and sources, for pasting elsewhere. */
export function answerForCopy(turn: Turn, titleOf: (id: string) => string, copy: Copy): string {
  const sources = turn.citations.map(
    (citation) => `${citationLabel(citation, citation.title ?? titleOf(citation.transcript_id))}: “${citation.text}”`,
  );
  return [turn.answer, "", turn.label ?? copy.askAi, ...(sources.length > 0 ? ["", ...sources] : []), "", copy.copyFooter].join("\n");
}

/** Badges worth a line of their own. Low confidence and Stop have their own wording. */
export function visibleBadges(turn: Turn): string[] {
  const badges = turn.badges ?? [];
  if (badges.length > 0) {
    return badges
      .filter((badge) => badge.kind !== "low_confidence" && badge.kind !== "stopped")
      .map((badge) => badge.detail)
      .filter(Boolean);
  }
  return turn.flags.filter((flag) => flag && flag !== "closest");
}

/** Merges a finished answer into its turn. Pure, so it is unit tested. */
export function applyDone(turn: Turn, done: ChatDone, copy: Copy): Turn {
  const answer = done.answer && done.answer.length >= turn.answer.length ? done.answer : turn.answer;
  const outcome = done.status ?? null;
  const refused = done.refused ?? (outcome === "refused" || done.confidence === "none" || isRefusal(answer, copy));
  return {
    ...turn,
    answer,
    citations: refused ? [] : done.citations.length > 0 ? done.citations : turn.citations,
    label: done.label ?? turn.label,
    confidence: done.confidence ?? turn.confidence,
    refused,
    stopped: done.stopped ?? outcome === "stopped",
    summary: done.summary ?? turn.summary,
    flags: done.flags ?? [],
    badges: done.badges ?? [],
    status: done.error || outcome === "failed" ? "error" : "done",
    error: done.error ?? null,
    progress: null,
    closest: done.closest ?? [],
    outcome,
    candidates: done.candidates ?? [],
    note: null,
    lowConfidence: done.low_confidence ?? done.confidence === "low",
    conversationId: done.conversation_id ?? turn.conversationId ?? null,
  };
}

/**
 * A `chat://` event belongs to the running turn only when it carries that turn's request id
 * (the core always sends it; the browser mock may leave it out).
 */
export function acceptsEvent(activeKey: string | null, key: string, requestId: string | undefined): boolean {
  return activeKey === key && (requestId === undefined || requestId === key);
}

function isAnswerModel(component: ComponentState & { role?: string | null }): boolean {
  return component.role === "chat" || /answer|chat|starter|qwen|gemma|llm/i.test(component.id);
}

type ModelState = { ready: boolean; progress: number | null; downloading: boolean };

/** Whether answers can run now, from `chat_status` and the answer model's download row. */
export async function readModelState(): Promise<ModelState | null> {
  try {
    const status = await invokeOptional<{ ready?: boolean }>("chat_status");
    const components = await invokeCommand<Array<ComponentState & { role?: string | null }>>("components_list").catch(
      () => [],
    );
    const component = Array.isArray(components) ? components.find(isAnswerModel) : undefined;
    const ready = status?.ready ?? (component ? component.status === "ready" : true);
    return { ready, progress: component?.progress ?? null, downloading: component?.status === "downloading" };
  } catch {
    return null;
  }
}

const MODEL_POLL_MS = 5000;

function AnswerText({ turn, onCite }: { turn: Turn; onCite: (citation: Citation) => void }) {
  const lines = answerParts(turn.answer);
  return (
    <VStack gap={2}>
      {lines.map((parts, lineIndex) => (
        <Text as="p" key={lineIndex}>
          {parts.map((part, index): ReactNode => {
            const citation = part.n != null ? citationFor(turn.citations, part.n) : undefined;
            if (!citation) {
              return part.text;
            }
            return (
              <Link key={index} tooltip={citation.text} onClick={() => onCite(citation)}>
                {part.text}
              </Link>
            );
          })}
        </Text>
      ))}
    </VStack>
  );
}

export function Ask({ onOpen }: AskProps) {
  const copy = useCopy();
  const { hasTranscripts, libraries, titleOf, askScope, setAskScope } = useLibrary();
  const [question, setQuestion] = useState("");
  const [turns, setTurns] = useState<Turn[]>([]);
  const [history, setHistory] = useState<ChatTurn[]>([]);
  const [chatbots, setChatbots] = useState<ChatbotProfile[]>([DEFAULT_CHATBOT]);
  const [chatbotId, setChatbotId] = useState<string>(DEFAULT_CHATBOT.id);
  const [scope, setScope] = useState<string>(ALL);
  const [scopedTranscript, setScopedTranscript] = useState<{ id: string; title: string } | null>(null);
  const [model, setModel] = useState<ModelState | null>(null);
  const [becameReady, setBecameReady] = useState(false);
  const [conversationId, setConversationId] = useState<string | null>(null);
  const [exported, setExported] = useState<string | null>(null);
  const [announce, setAnnounce] = useState("");
  const active = useRef<string | null>(null);
  const finished = useRef<Set<string>>(new Set());
  const unlisten = useRef<Unlisten[]>([]);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const consumedScope = useRef(false);

  const busy = turns.some((turn) => turn.status === "streaming");
  const chatbot = chatbots.find((item) => item.id === chatbotId) ?? chatbots[0] ?? DEFAULT_CHATBOT;
  const userLibraries = libraries.filter((item) => !item.is_default);

  const loadHistory = useCallback(() => {
    void invokeCommand<unknown>("chat_list")
      .then((raw) => setHistory(toChatTurns(raw)))
      .catch(() => setHistory([]));
  }, []);

  useEffect(() => {
    void invokeCommand<unknown>("chatbot_list")
      .then((raw) => {
        const list = toChatbots(raw, DEFAULT_CHATBOT);
        if (list.length > 0) {
          setChatbots(list);
          setChatbotId((current) => (list.some((item) => item.id === current) ? current : list[0].id));
        }
      })
      .catch(() => undefined);
    void readModelState().then(setModel);
    loadHistory();
    return () => {
      unlisten.current.forEach((stop) => stop());
      unlisten.current = [];
    };
  }, [loadHistory]);

  // While the answer model downloads or starts, check again every few seconds; say once when it is ready.
  const waiting = model !== null && !model.ready;
  useEffect(() => {
    if (!waiting) {
      return;
    }
    const timer = setInterval(() => {
      void readModelState().then((next) => {
        if (!next) {
          return;
        }
        setModel(next);
        if (next.ready) {
          setBecameReady(true);
        }
      });
    }, MODEL_POLL_MS);
    return () => clearInterval(timer);
  }, [waiting]);

  const updateTurn = useCallback((key: string, change: (turn: Turn) => Turn) => {
    setTurns((current) => current.map((turn) => (turn.key === key ? change(turn) : turn)));
  }, []);

  const finish = useCallback(
    (key: string, done: ChatDone) => {
      if (finished.current.has(key)) {
        return;
      }
      finished.current.add(key);
      if (active.current === key) {
        active.current = null;
      }
      unlisten.current.forEach((stop) => stop());
      unlisten.current = [];
      setTurns((current) => current.map((turn) => (turn.key === key ? applyDone(turn, done, copy) : turn)));
      if (done.conversation_id) {
        setConversationId(done.conversation_id);
      }
      setAnnounce(copy.askComplete);
      loadHistory();
    },
    [copy, loadHistory],
  );

  const send = useCallback(
    async (text: string, summary = false, transcriptId?: string) => {
      const asked = text.trim();
      if (!hasTranscripts || !asked || active.current) {
        return;
      }
      const key = makeId();
      active.current = key;
      setExported(null);
      setAnnounce("");
      setTurns((current) => [...current, newTurn(key, asked, summary)]);
      setQuestion("");
      const accept = (requestId: string | undefined) => acceptsEvent(active.current, key, requestId);
      unlisten.current = await Promise.all([
        listenEvent<unknown>(EVENTS.chatSources, (payload) => {
          const sources = toSources(payload);
          if (sources && accept(sources.request_id)) {
            updateTurn(key, (turn) => ({ ...turn, citations: sources.sources, confidence: sources.confidence }));
          }
        }),
        listenEvent<unknown>(EVENTS.chatStatus, (payload) => {
          const status = toChatStatus(payload);
          if (status && accept(status.request_id)) {
            updateTurn(key, (turn) => ({ ...turn, note: status.text }));
          }
        }),
        listenEvent<unknown>(EVENTS.chatDelta, (payload) => {
          const delta = toDelta(payload);
          if (!delta || !accept(delta.request_id)) {
            return;
          }
          updateTurn(key, (turn) => ({ ...turn, answer: turn.answer + delta.text, note: null }));
          if (/[.!?;]\s*$/.test(delta.text)) {
            setAnnounce(delta.text.trim());
          }
        }),
        listenEvent<unknown>(EVENTS.chatProgress, (payload) => {
          const progress = toProgress(payload);
          if (progress && accept(progress.request_id)) {
            updateTurn(key, (turn) => ({ ...turn, progress: { done: progress.done, total: progress.total } }));
          }
        }),
        listenEvent<unknown>(EVENTS.chatDone, (payload) => {
          const done = toDone(payload);
          if (accept(done.request_id)) {
            finish(key, done);
          }
        }),
      ]);
      try {
        const scopedId = transcriptId ?? (scope === "transcript" ? (scopedTranscript?.id ?? null) : null);
        const result = await invokeCommand<unknown>("chat_ask", {
          question: asked,
          chatbot: chatbot.id,
          library: scope === ALL || scope === "transcript" ? null : scope,
          transcript_id: scopedId,
          request_id: key,
          summary,
          conversation_id: conversationId,
        });
        if (isAnswerEventList(result)) {
          finish(key, doneFromEvents(result));
        } else if (result && typeof result === "object" && !("streaming" in result)) {
          // The command returns the same `ChatDone` the `chat://done` event carried.
          finish(key, toDone(result));
        }
      } catch (error) {
        finish(key, { citations: [], error: errorText(error) || copy.askFailed });
      }
    },
    [chatbot.id, conversationId, copy.askFailed, finish, hasTranscripts, scope, scopedTranscript, updateTurn],
  );

  const stop = useCallback(() => {
    const key = active.current;
    if (!key) {
      return;
    }
    void invokeCommand("chat_stop", { request_id: key }).catch(() => undefined);
    setTimeout(() => {
      if (active.current === key) {
        finish(key, { citations: [], stopped: true, status: "stopped" });
      }
    }, STOP_GRACE_MS);
  }, [finish]);

  // A question scope handed over from the Reader.
  useEffect(() => {
    if (!askScope || consumedScope.current) {
      return;
    }
    consumedScope.current = true;
    setScopedTranscript({ id: askScope.transcriptId, title: askScope.title });
    setScope("transcript");
    const pending = askScope;
    setAskScope(null);
    if (pending.summary) {
      void send(fill(copy.askSummaryQuestion, { title: pending.title }), true, pending.transcriptId);
    }
  }, [askScope, copy.askSummaryQuestion, send, setAskScope]);

  // Enter asks, Shift+Enter adds a line, Esc stops.
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && active.current) {
        event.preventDefault();
        stop();
        return;
      }
      if (event.key !== "Enter" || event.shiftKey || event.isComposing) {
        return;
      }
      if (!textarea.current || event.target !== textarea.current) {
        return;
      }
      event.preventDefault();
      void send(textarea.current.value);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [send, stop]);

  async function openConversation(turn: ChatTurn, index: number) {
    const id = turn.conversation_id ?? turn.id ?? null;
    let loaded: Turn[] = [];
    if (id) {
      try {
        loaded = toConversation(await invokeCommand<unknown>("chat_get", { conversation_id: id })).map((item, position) =>
          applyDone(newTurn(`history-${id}-${position}`, item.question, false), item.done, copy),
        );
      } catch {
        loaded = [];
      }
    }
    if (loaded.length === 0 && turn.answer) {
      loaded = [
        applyDone(
          newTurn(`history-${index}`, turn.question, false),
          { answer: turn.answer, citations: turn.citations ?? [], label: turn.label ?? null, conversation_id: id },
          copy,
        ),
      ];
    }
    if (loaded.length === 0) {
      setQuestion(turn.question);
      return;
    }
    if (turn.chatbot && chatbots.some((item) => item.id === turn.chatbot)) {
      setChatbotId(turn.chatbot);
    }
    setConversationId(id);
    setTurns(loaded);
  }

  const scopeOptions = [
    { value: ALL, label: copy.searchAllLibraries },
    ...userLibraries.map((item) => ({ value: item.id, label: item.name })),
    ...(scopedTranscript ? [{ value: "transcript", label: fill(copy.askScopeTranscript, { title: scopedTranscript.title }) }] : []),
  ];
  const chatbotOptions = chatbots.map((item) => ({ value: item.id, label: item.name }));
  const latest = [...turns].reverse().find((turn) => turn.status !== "streaming");

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.askTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.askBody}
      </Text>
      {hasTranscripts && model && !model.ready ? (
        <Banner
          status="info"
          title={
            model.downloading && model.progress != null
              ? fill(copy.askModelProgress, { percent: model.progress })
              : copy.componentsGettingReady
          }
        />
      ) : null}
      {hasTranscripts && becameReady && turns.length === 0 ? <Banner status="success" title={copy.askModelReady} /> : null}
      {hasTranscripts && chatbot.starters.length > 0 && turns.length === 0 ? (
        <List header={copy.askStarters} hasDividers>
          {chatbot.starters.map((item) => (
            <ListItem key={item} label={item} onClick={() => setQuestion(item)} />
          ))}
        </List>
      ) : null}
      {turns.length > 0 ? (
        <ChatMessageList isStreaming={busy} align="top" gap={4}>
          {turns.map((turn) => (
            <TurnView
              key={turn.key}
              turn={turn}
              copy={copy}
              chatbotName={chatbot.name}
              titleOf={titleOf}
              onCite={(citation) => onOpen(citation.transcript_id, citation.timestamp)}
              onPick={(transcript) =>
                void send(fill(copy.askSummaryQuestion, { title: transcript.title }), true, transcript.id)
              }
            />
          ))}
        </ChatMessageList>
      ) : !hasTranscripts ? (
        <EmptyState title={copy.askIdle} description={copy.addFootnote} headingLevel={2} />
      ) : null}
      <VisuallyHidden role="status" aria-live="polite">
        {announce}
      </VisuallyHidden>
      {hasTranscripts ? (
        <VStack gap={3}>
          <TextArea
            ref={textarea}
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
              isDisabled={!question.trim() || busy}
              onClick={() => {
                void send(question);
              }}
            />
            {busy ? <Button label={copy.askStop} variant="secondary" size="lg" onClick={stop} /> : null}
            <Button
              label={scope === "transcript" ? copy.readerSummarize : copy.askSummarize}
              variant="secondary"
              size="lg"
              isDisabled={busy}
              onClick={() => {
                const title = scope === "transcript" && scopedTranscript ? scopedTranscript.title : copy.askAllTranscripts;
                void send(fill(copy.askSummaryQuestion, { title }), true);
              }}
            />
          </HStack>
          <HStack gap={3} wrap="wrap">
            <Selector
              label={copy.askChatbot}
              options={chatbotOptions}
              value={chatbot.id}
              onChange={(value) => {
                if (typeof value === "string" && value !== chatbot.id) {
                  setChatbotId(value);
                  setConversationId(null);
                }
              }}
            />
            <Selector
              label={copy.askScope}
              options={scopeOptions}
              value={scope}
              onChange={(value) => setScope(typeof value === "string" ? value : ALL)}
            />
          </HStack>
          <Text as="p" color="secondary">
            {copy.askAiWarning}
          </Text>
        </VStack>
      ) : null}
      {latest ? (
        <HStack gap={3} wrap="wrap">
          <Button
            label={copy.askExport}
            variant="secondary"
            size="lg"
            className="ms-copy-action"
            onClick={() => {
              void invokeCommand<unknown>("chat_export", { conversation_id: conversationId }).then(async (raw) => {
                const path = toPathResult(raw);
                if (path && /^[A-Za-z]:\\|^\\\\/.test(path)) {
                  setExported(fill(copy.askExportedTo, { path }));
                  return;
                }
                if (typeof raw === "string" && raw) {
                  await navigator.clipboard.writeText(raw).catch(() => undefined);
                }
                setExported(copy.askExported);
              });
            }}
          />
          <Button
            label={copy.askNewChat}
            variant="secondary"
            size="lg"
            isDisabled={busy}
            onClick={() => {
              setTurns([]);
              setExported(null);
              setConversationId(null);
            }}
          />
        </HStack>
      ) : null}
      {exported ? <Text as="p">{exported}</Text> : null}
      {history.length > 0 ? (
        <VStack gap={3}>
          <List header={copy.askHistory} hasDividers>
            {history.slice(0, 20).map((turn, index) => (
              <ListItem
                key={turn.id ?? `${turn.question}-${index}`}
                label={turn.question}
                description={turn.chatbot ? (chatbots.find((item) => item.id === turn.chatbot)?.name ?? undefined) : undefined}
                onClick={() => {
                  void openConversation(turn, index);
                }}
              />
            ))}
          </List>
          <HStack gap={3}>
            <Button
              label={copy.askClear}
              variant="secondary"
              size="lg"
              isDisabled={busy}
              onClick={() => {
                void invokeCommand("chat_delete", { all: true }).then(() => {
                  setTurns([]);
                  setHistory([]);
                  setExported(null);
                  setConversationId(null);
                });
              }}
            />
          </HStack>
        </VStack>
      ) : null}
    </VStack>
  );
}

function TurnView({
  turn,
  copy,
  chatbotName,
  titleOf,
  onCite,
  onPick,
}: {
  turn: Turn;
  copy: Copy;
  chatbotName: string;
  titleOf: (id: string) => string;
  onCite: (citation: Citation) => void;
  onPick: (transcript: Transcript) => void;
}) {
  const streaming = turn.status === "streaming";
  const badges = streaming ? [] : visibleBadges(turn);
  const conversation = turn.conversationId ?? null;
  return (
    <>
      <ChatMessage sender="user">
        <ChatMessageBubble>
          <Text as="span">{turn.question}</Text>
        </ChatMessageBubble>
      </ChatMessage>
      <ChatMessage sender="assistant" name={chatbotName}>
        <ChatMessageBubble variant="ghost">
          <VStack gap={3}>
            {streaming && turn.progress ? (
              <ProgressBar
                label={fill(copy.askSummaryProgress, { done: turn.progress.done, total: turn.progress.total })}
                value={Math.round((turn.progress.done * 100) / turn.progress.total)}
              />
            ) : null}
            {streaming && !turn.answer ? (
              <Text as="p" color="secondary">
                {turn.note ?? (turn.summary ? copy.askSummarizing : copy.askLooking)}
              </Text>
            ) : null}
            {turn.answer ? <AnswerText turn={turn} onCite={onCite} /> : null}
            {turn.error ? <Banner status="error" title={copy.askStopped} description={turn.error} /> : null}
            {turn.stopped ? <ChatSystemMessage>{copy.askStoppedNote}</ChatSystemMessage> : null}
            {!streaming && turn.outcome === "pick_transcript" && (turn.candidates ?? []).length > 0 ? (
              <List header={copy.askPickTranscript} hasDividers>
                {(turn.candidates ?? []).map((candidate) => (
                  <ListItem key={candidate.id} label={candidate.title} onClick={() => onPick(candidate)} />
                ))}
              </List>
            ) : null}
            {!streaming && !turn.refused && turn.lowConfidence ? <Banner status="warning" title={copy.askLow} /> : null}
            {badges.map((detail) => (
              <Banner key={detail} status="warning" title={detail} />
            ))}
            {!streaming && turn.refused && turn.closest.length > 0 ? (
              <Collapsible trigger={copy.askClosest} defaultIsOpen={false}>
                <List hasDividers>
                  {turn.closest.map((citation, index) => (
                    <ListItem
                      key={`${citation.transcript_id}-${citation.timestamp}-${index}`}
                      label={citation.text}
                      description={`${citation.title ?? titleOf(citation.transcript_id)} @ ${citation.timestamp}`}
                      onClick={() => onCite(citation)}
                    />
                  ))}
                </List>
              </Collapsible>
            ) : null}
            {!streaming && turn.answer && !turn.refused && turn.outcome !== "no_model" ? (
              <Text as="p" color="secondary">
                {turn.label ?? (turn.summary ? copy.askSummary : copy.askAi)}
              </Text>
            ) : null}
            {turn.citations.length > 0 ? (
              <VStack gap={2}>
                <Heading level={2}>{copy.askSources}</Heading>
                <List hasDividers>
                  {turn.citations.map((citation, index) => {
                    const title = citation.title ?? titleOf(citation.transcript_id);
                    const link = sourceLink(citation);
                    const timed = citation.start_ms != null || /^\d/.test(citation.timestamp);
                    return (
                      <ListItem
                        key={`${citation.transcript_id}-${citation.timestamp}-${index}`}
                        label={<Text>{citation.text}</Text>}
                        description={citationLabel({ ...citation, n: citation.n ?? index + 1 }, title)}
                        endContent={
                          <HStack gap={2} wrap="wrap">
                            <Button
                              label={timed ? `${copy.openAt} ${citation.timestamp}` : copy.readerShowLine}
                              variant="secondary"
                              onClick={() => onCite(citation)}
                            />
                            {link ? <OpenSourceButton label={copy.openSource} url={link} /> : null}
                          </HStack>
                        }
                      />
                    );
                  })}
                </List>
              </VStack>
            ) : null}
            {!streaming && turn.answer && !turn.refused ? (
              <HStack gap={2} wrap="wrap">
                <CopyButton
                  label={copy.askCopyAnswer}
                  text={async () =>
                    (conversation ? await invokeOptional<string>("copy_answer", { conversation_id: conversation }).catch(() => undefined) : undefined) ||
                    answerForCopy(turn, titleOf, copy)
                  }
                />
                {turn.citations.length > 0 ? (
                  <CopyButton
                    label={copy.readerCopy}
                    text={async () =>
                      (conversation
                        ? await invokeOptional<string>("copy_cited_passages", { conversation_id: conversation }).catch(() => undefined)
                        : undefined) ||
                      turn.citations
                        .map((citation) => citedPassage(citation, citation.title ?? titleOf(citation.transcript_id), copy))
                        .join("\n\n")
                    }
                  />
                ) : null}
              </HStack>
            ) : null}
          </VStack>
        </ChatMessageBubble>
      </ChatMessage>
    </>
  );
}
