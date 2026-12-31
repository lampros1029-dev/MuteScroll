import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import {
  ChatMessage,
  ChatMessageBubble,
  ChatMessageList,
  ChatMessageMetadata,
  ChatSystemMessage,
} from "@astryxdesign/core/Chat";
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
import { catalogs, fill, useCopy, type Copy } from "../../copy";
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
import { languageInSentence, type Language } from "../../languages";
import { useLibrary } from "../library";
import { useSettingsView } from "../SafeModeBanner";
import { useComponents } from "../shell/components-store";
import type { ComponentRow, PanelSummary } from "../shell/components-model";
import { useShellStrings, type ShellStrings } from "../shell/strings";
import { useUiLanguage } from "../theme";
import { DEFAULT_CHATBOT, localizeChatbot, starterTitles } from "./Chatbot";
import { chatbotReadiness } from "./Home";
import { citedPassage, CopyButton, OpenSourceButton } from "./Reader";

type AskProps = {
  onOpen: (id: string, timestamp?: string) => void;
  /** Library to ask about when the screen opens ("Chat with this library"). */
  initialLibrary?: string | null;
  /** Opens Components ("Show downloads") while answers wait for the answer model. */
  onComponents?: () => void;
  /** Opens Search with this text ("Search instead"). */
  onSearch?: (text: string) => void;
};

export type AnswerReadiness = { status: "info" | "warning" | "success"; title: string };

/**
 * Why answers cannot run yet, the same states Home shows (plan 6.4/6.9): the model downloads,
 * is paused, failed, waits for offline mode, needs a download, or is on disk and starting.
 */
export function answerReadiness(
  summary: PanelSummary,
  rows: readonly ComponentRow[],
  s: ShellStrings,
  offline: boolean,
): AnswerReadiness {
  if (!summary.answersPossible) {
    return { status: "info", title: s.homeChatbotSmallPc };
  }
  if (summary.chatReady) {
    return { status: "info", title: s.homeChatbotStarting };
  }
  if (offline && summary.answersAsked) {
    return { status: "warning", title: s.homeChatbotOffline };
  }
  if (summary.chatStatus === "failed") {
    return { status: "warning", title: s.homeChatbotFailed };
  }
  const line = chatbotReadiness(summary, rows.length > 0, s);
  return line && line.status !== "success" ? line : { status: "info", title: s.homeChatbotNeedsDownload };
}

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
  /** The chat profile that answered (`ChatDone.chatbot_id`). */
  chatbotId?: string | null;
  /** `en` or `el`: the language the answer is written in. */
  language?: string | null;
  model?: string | null;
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

/**
 * True when the answer says the transcripts do not cover the question. An answer follows the
 * language of the question, not of the UI, so the sentence of every language counts.
 */
export function isRefusal(answer: string): boolean {
  const text = answer.trim().toLowerCase();
  return (
    Object.values(catalogs).some((copy) => text.startsWith(copy.askRefusal.toLowerCase().replace(/\.$/, ""))) ||
    /not found in your transcripts/i.test(text)
  );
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

/** The AI label of an answer or summary; without a model name it still says AI. */
export function aiLabel(turn: Turn, copy: Copy): string {
  return turn.label ?? (turn.summary ? copy.askSummary : copy.askAi);
}

/** The finished answer with its AI label and sources, for pasting elsewhere. */
export function answerForCopy(turn: Turn, titleOf: (id: string) => string, copy: Copy): string {
  const sources = turn.citations.map(
    (citation) => `${citationLabel(citation, citation.title ?? titleOf(citation.transcript_id))}: “${citation.text}”`,
  );
  return [turn.answer, "", aiLabel(turn, copy), ...(sources.length > 0 ? ["", ...sources] : []), "", copy.copyFooter].join("\n");
}

/**
 * What "Answer from" means before the user picks a library: a chat profile with libraries answers
 * only from those (the core uses them when no library is sent), so the option names them.
 */
export function defaultScopeLabel(
  chatbot: Pick<ChatbotProfile, "libraries">,
  libraries: readonly { id: string; name: string }[],
  allLabel: string,
): string {
  const names = (chatbot.libraries ?? [])
    .map((id) => libraries.find((item) => item.id === id)?.name)
    .filter((name): name is string => Boolean(name));
  return names.length > 0 ? names.join(", ") : allLabel;
}

/** The line under a stopped answer: it says nothing was written when Stop came before the first word. */
export function stoppedNote(turn: Pick<Turn, "answer">, copy: Pick<Copy, "askStoppedNote" | "askStoppedEmpty">): string {
  return turn.answer.trim() ? copy.askStoppedNote : copy.askStoppedEmpty;
}

/** A quoted passage keeps one line per timestamped segment, as the core sends it. */
export function quotedLines(text: string): string[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

/** The lines of the whole passage window that are not already quoted (for "Show the whole passage"). */
export function moreLines(text: string, context: string | undefined): string[] {
  if (!context) {
    return [];
  }
  const quoted = new Set(quotedLines(text));
  const all = quotedLines(context);
  return all.length > quoted.size && all.some((line) => !quoted.has(line)) ? all : [];
}

function QuotedLines({ text, context, copy }: { text: string; context?: string; copy: Copy }) {
  const whole = moreLines(text, context);
  return (
    <VStack gap={1}>
      {quotedLines(text).map((line, index) => (
        <Text key={index} as="p">
          {line}
        </Text>
      ))}
      {whole.length > 0 ? (
        <Collapsible
          trigger={
            <Text type="supporting" color="secondary">
              {copy.askShowMore}
            </Text>
          }
          defaultIsOpen={false}
        >
          <VStack gap={1}>
            {whole.map((line, index) => (
              <Text key={index} as="p" color="secondary">
                {line}
              </Text>
            ))}
          </VStack>
        </Collapsible>
      ) : null}
    </VStack>
  );
}

/** Badges with their own wording elsewhere: low confidence, Stop, and the length limit. */
const OWN_LINE_BADGES = new Set(["low_confidence", "stopped", "truncated"]);

/** Badges worth a line of their own. Low confidence, Stop and the length limit have their own wording. */
export function visibleBadges(turn: Turn): string[] {
  const badges = turn.badges ?? [];
  if (badges.length > 0) {
    return badges
      .filter((badge) => !OWN_LINE_BADGES.has(badge.kind))
      .map((badge) => badge.detail)
      .filter(Boolean);
  }
  return turn.flags.filter((flag) => flag && flag !== "closest");
}

/** The answer hit the length limit for this PC's model (badge kind `truncated`). */
export function isTruncated(turn: Turn): boolean {
  return (turn.badges ?? []).some((badge) => badge.kind === "truncated");
}

/** "Answer in Greek" when the answer's language is not the UI language. */
export function answerLanguageNote(turn: Turn, uiLanguage: Language, copy: Copy): string | null {
  if (!turn.language || turn.language === uiLanguage) {
    return null;
  }
  const language = languageInSentence(turn.language, uiLanguage);
  return language ? fill(copy.askAnswerIn, { language }) : null;
}

/** Merges a finished answer into its turn. Pure, so it is unit tested. */
export function applyDone(turn: Turn, done: ChatDone, copy: Copy): Turn {
  const answer = done.answer && done.answer.length >= turn.answer.length ? done.answer : turn.answer;
  const outcome = done.status ?? null;
  const refused = done.refused ?? (outcome === "refused" || done.confidence === "none" || isRefusal(answer));
  const model = done.model ?? turn.model ?? null;
  const summary = done.summary ?? (done.kind ? done.kind === "summary" : turn.summary);
  return {
    ...turn,
    answer,
    citations: refused ? [] : done.citations.length > 0 ? done.citations : turn.citations,
    label: done.label ?? (done.model ? fill(summary ? copy.askAiSummaryFrom : copy.askAiFrom, { model: done.model }) : null) ?? turn.label,
    confidence: done.confidence ?? turn.confidence,
    refused,
    stopped: done.stopped ?? outcome === "stopped",
    summary,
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
    chatbotId: done.chatbot_id ?? turn.chatbotId ?? null,
    language: done.language ?? turn.language ?? null,
    model,
  };
}

/** The chat on the screen: its questions and answers, and the id the core stores them under. */
type ShownChat = { id: string | null; turns: Turn[] };

/** Puts a finished answer into the shown chat. A chat without that question stays as it is. */
export function finishedChat(chat: ShownChat, key: string, done: ChatDone, copy: Copy): ShownChat {
  if (!chat.turns.some((turn) => turn.key === key)) {
    return chat;
  }
  return {
    id: done.conversation_id || chat.id,
    turns: chat.turns.map((turn) => (turn.key === key ? applyDone(turn, done, copy) : turn)),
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

type ModelState = {
  ready: boolean;
  /** The app has just started: a question waits for the model, if one is installed. */
  starting: boolean;
  progress: number | null;
  downloading: boolean;
};

/** Whether answers can run now, from `chat_status` and the answer model's download row. */
export async function readModelState(): Promise<ModelState | null> {
  try {
    const status = await invokeOptional<{ ready?: boolean; starting?: boolean }>("chat_status");
    const components = await invokeCommand<Array<ComponentState & { role?: string | null }>>("components_list").catch(
      () => [],
    );
    const component = Array.isArray(components) ? components.find(isAnswerModel) : undefined;
    const ready = status?.ready ?? (component ? component.status === "ready" : true);
    return {
      ready,
      starting: status?.starting === true,
      progress: component?.progress ?? null,
      downloading: component?.status === "downloading",
    };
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

export function Ask({ onOpen, initialLibrary = null, onComponents, onSearch }: AskProps) {
  const copy = useCopy();
  const s = useShellStrings();
  const uiLanguage = useUiLanguage();
  const { hasTranscripts, libraries, transcripts, titleOf, askScope, setAskScope } = useLibrary();
  const { rows: componentRows, summary: componentSummary } = useComponents();
  const settingsView = useSettingsView();
  const [question, setQuestion] = useState("");
  const [{ id: conversationId, turns }, setChat] = useState<ShownChat>({ id: null, turns: [] });
  const [history, setHistory] = useState<ChatTurn[]>([]);
  const [chatbots, setChatbots] = useState<ChatbotProfile[]>([DEFAULT_CHATBOT]);
  const [chatbotId, setChatbotId] = useState<string>(DEFAULT_CHATBOT.id);
  const [scope, setScope] = useState<string>(initialLibrary ?? ALL);
  const [scopedTranscript, setScopedTranscript] = useState<{ id: string; title: string } | null>(null);
  const [model, setModel] = useState<ModelState | null>(null);
  const [becameReady, setBecameReady] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [clearProblem, setClearProblem] = useState<string | null>(null);
  const [announce, setAnnounce] = useState("");
  const active = useRef<string | null>(null);
  const finished = useRef<Set<string>>(new Set());
  const unlisten = useRef<Unlisten[]>([]);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const consumedScope = useRef(false);

  const busy = turns.some((turn) => turn.status === "streaming");
  /** The newest question, scrolled to the top when it is asked so its answer streams in view. */
  const lastQuestion = useRef<HTMLElement | null>(null);
  const shownTurns = useRef(0);
  const lastStreaming = turns[turns.length - 1]?.status === "streaming";
  const titles = useMemo(
    () => starterTitles(transcripts),
    [transcripts],
  );
  const shownChatbots = useMemo(
    () => chatbots.map((item) => localizeChatbot(item, copy, titles)),
    [chatbots, copy, titles],
  );
  const chatbot = shownChatbots.find((item) => item.id === chatbotId) ?? shownChatbots[0] ?? DEFAULT_CHATBOT;
  const readiness = answerReadiness(componentSummary, componentRows, s, settingsView?.offline === true);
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
  // Right after a start nobody knows yet whether a model is there: look again, and say nothing.
  const missing = useRef(false);
  const waiting = model !== null && (!model.ready || model.starting);
  useEffect(() => {
    if (model && !model.ready) {
      missing.current = true;
    }
  }, [model]);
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
        if (next.ready && !next.starting && missing.current) {
          missing.current = false;
          setBecameReady(true);
        }
      });
    }, MODEL_POLL_MS);
    return () => clearInterval(timer);
  }, [waiting]);

  const updateTurn = useCallback((key: string, change: (turn: Turn) => Turn) => {
    setChat((current) => ({ ...current, turns: current.turns.map((turn) => (turn.key === key ? change(turn) : turn)) }));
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
      setChat((current) => finishedChat(current, key, done, copy));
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
      setChat((current) => ({ ...current, turns: [...current.turns, newTurn(key, asked, summary)] }));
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
    // An answer that is being written stays on the screen, with its Stop button.
    if (active.current) {
      return;
    }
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
    // A question asked while the chat was loading comes first.
    if (active.current) {
      return;
    }
    if (loaded.length === 0) {
      setQuestion(turn.question);
      return;
    }
    if (turn.chatbot && chatbots.some((item) => item.id === turn.chatbot)) {
      setChatbotId(turn.chatbot);
    }
    setChat({ id, turns: loaded });
  }

  useEffect(() => {
    if (turns.length > shownTurns.current && lastStreaming) {
      const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
      lastQuestion.current?.scrollIntoView?.({ block: "start", behavior: reduced ? "auto" : "smooth" });
    }
    shownTurns.current = turns.length;
  }, [turns.length, lastStreaming]);

  const scopeOptions = [
    { value: ALL, label: defaultScopeLabel(chatbot, libraries, copy.searchAllLibraries) },
    ...userLibraries.map((item) => ({ value: item.id, label: item.name })),
    ...(scopedTranscript ? [{ value: "transcript", label: fill(copy.askScopeTranscript, { title: scopedTranscript.title }) }] : []),
  ];
  const chatbotOptions = shownChatbots.map((item) => ({ value: item.id, label: item.name }));
  const latest = [...turns].reverse().find((turn) => turn.status !== "streaming");

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.askTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.askBody}
      </Text>
      {hasTranscripts && model && !model.ready ? (
        <Banner
          status={readiness.status}
          title={readiness.title}
          endContent={
            <HStack gap={2} wrap="wrap">
              {onSearch ? <Button label={s.homeSearchNow} variant="secondary" onClick={() => onSearch("")} /> : null}
              {onComponents && !componentSummary.chatReady && componentSummary.answersPossible ? (
                <Button label={s.homeShowDownloads} variant="secondary" onClick={onComponents} />
              ) : null}
            </HStack>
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
          {turns.map((turn, index) => (
            <TurnView
              key={turn.key}
              questionRef={index === turns.length - 1 ? lastQuestion : undefined}
              turn={turn}
              copy={copy}
              chatbotName={shownChatbots.find((item) => item.id === turn.chatbotId)?.name ?? chatbot.name}
              noModelNote={readiness.title}
              onSearch={onSearch}
              onAskAgain={busy || turn.summary ? undefined : () => void send(turn.question)}
              uiLanguage={uiLanguage}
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
              isDisabled={busy}
              onChange={(value) => {
                // Another profile starts another chat, so not while this one is being answered.
                if (typeof value === "string" && value !== chatbot.id && !active.current) {
                  setChatbotId(value);
                  setChat((current) => ({ ...current, id: null }));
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
            {turns.length === 0 ? copy.askAiNotice : copy.askAiWarning}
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
              setChat({ id: null, turns: [] });
              setExported(null);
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
                description={turn.chatbot ? (shownChatbots.find((item) => item.id === turn.chatbot)?.name ?? undefined) : undefined}
                isDisabled={busy}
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
              onClick={() => setConfirmClear(true)}
            />
          </HStack>
          {clearProblem ? <Banner status="error" title={clearProblem} /> : null}
          <AlertDialog
            isOpen={confirmClear}
            onOpenChange={setConfirmClear}
            title={copy.askClearTitle}
            description={copy.askClearBody}
            actionLabel={copy.askClear}
            actionVariant="destructive"
            cancelLabel={copy.connectCancel}
            onAction={() => {
              setClearProblem(null);
              void invokeCommand("chat_delete", { all: true })
                .then(() => {
                  setChat({ id: null, turns: [] });
                  setHistory([]);
                  setExported(null);
                })
                .catch((problem: unknown) => {
                  setClearProblem(fill(s.repFailed, { action: copy.askClear, reason: errorText(problem) }).trim());
                })
                .finally(() => setConfirmClear(false));
            }}
          />
        </VStack>
      ) : null}
    </VStack>
  );
}

function TurnView({
  questionRef,
  turn,
  copy,
  chatbotName,
  titleOf,
  onCite,
  onPick,
  uiLanguage,
  noModelNote,
  onSearch,
  onAskAgain,
}: {
  questionRef?: Ref<HTMLElement>;
  turn: Turn;
  copy: Copy;
  chatbotName: string;
  uiLanguage: Language;
  titleOf: (id: string) => string;
  onCite: (citation: Citation) => void;
  onPick: (transcript: Transcript) => void;
  /** Shown instead of the core's text when no answer model was ready. */
  noModelNote?: string;
  onSearch?: (text: string) => void;
  onAskAgain?: () => void;
}) {
  const streaming = turn.status === "streaming";
  const badges = streaming ? [] : visibleBadges(turn);
  const conversation = turn.conversationId ?? null;
  const languageNote = streaming ? null : answerLanguageNote(turn, uiLanguage, copy);
  return (
    <>
      <ChatMessage sender="user" ref={questionRef}>
        <ChatMessageBubble>
          <Text as="span">{turn.question}</Text>
        </ChatMessageBubble>
      </ChatMessage>
      <ChatMessage sender="assistant" name={chatbotName}>
        <ChatMessageBubble
          variant="ghost"
          metadata={languageNote ? <ChatMessageMetadata footer={languageNote} /> : undefined}
        >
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
            {turn.answer && !(turn.outcome === "no_model" && noModelNote) ? <AnswerText turn={turn} onCite={onCite} /> : null}
            {!streaming && turn.outcome === "no_model" && noModelNote ? (
              <Text as="p" color="secondary">
                {noModelNote}
              </Text>
            ) : null}
            {turn.error ? <Banner status="error" title={copy.askStopped} description={turn.error} /> : null}
            {turn.stopped ? (
              <ChatSystemMessage>{stoppedNote(turn, copy)}</ChatSystemMessage>
            ) : null}
            {!streaming && turn.outcome === "pick_transcript" && (turn.candidates ?? []).length > 0 ? (
              <List header={copy.askPickTranscript} hasDividers>
                {(turn.candidates ?? []).map((candidate) => (
                  <ListItem key={candidate.id} label={candidate.title} onClick={() => onPick(candidate)} />
                ))}
              </List>
            ) : null}
            {!streaming && !turn.refused && turn.lowConfidence ? <Banner status="warning" title={copy.askLow} /> : null}
            {!streaming && isTruncated(turn) ? <Banner status="info" title={copy.askTruncated} /> : null}
            {badges.map((detail) => (
              <Banner key={detail} status="warning" title={detail} />
            ))}
            {!streaming && (turn.refused || turn.outcome === "no_model") && onSearch ? (
              <HStack gap={2} wrap="wrap">
                <Button label={copy.askSearchInstead} variant="secondary" onClick={() => onSearch(turn.question)} />
              </HStack>
            ) : null}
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
                {aiLabel(turn, copy)}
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
                        label={<QuotedLines text={citation.text} context={citation.context} copy={copy} />}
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
                {onSearch && !turn.summary ? (
                  <Button label={copy.askSearchForThis} variant="ghost" onClick={() => onSearch(turn.question)} />
                ) : null}
                {onAskAgain ? <Button label={copy.askAgain} variant="ghost" onClick={onAskAgain} /> : null}
              </HStack>
            ) : null}
          </VStack>
        </ChatMessageBubble>
      </ChatMessage>
    </>
  );
}
