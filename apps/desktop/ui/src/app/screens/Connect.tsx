import { useEffect, useState } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { CheckboxList, CheckboxListItem } from "@astryxdesign/core/CheckboxList";
import { CodeBlock } from "@astryxdesign/core/CodeBlock";
import { Collapsible } from "@astryxdesign/core/Collapsible";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Heading } from "@astryxdesign/core/Heading";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Switch } from "@astryxdesign/core/Switch";
import { Tab, TabList } from "@astryxdesign/core/TabList";
import { Text } from "@astryxdesign/core/Text";
import { catalogs, fill, useCopy, type Copy } from "../../copy";
import { kindText } from "../../copy/kinds";
import type { AssistantsState, ConnectionLogEntry, ConnectPreview, ConnectResult } from "../../ipc/bindings";
import {
  toAssistantsState,
  toConnectionLog,
  toConnectResult,
  toDetected,
  toPreview,
  toSelfTest,
} from "../../ipc/adapters";
import { EVENTS } from "../../ipc/bindings";
import { errorText, invokeCommand, listenEvent, type Unlisten } from "../../ipc/client";
import { ASSISTANTS_CHANGED } from "../AssistantPrompt";
import { useLibrary } from "../library";
import { useUiLanguage, type UiLanguage } from "../theme";
import { CopyButton } from "./Reader";

export type AssistantId = "claude-code" | "codex" | "cursor" | "claude-desktop" | "vscode" | "more";

export const ASSISTANT_IDS: AssistantId[] = ["claude-code", "codex", "cursor", "claude-desktop", "vscode", "more"];

/** In-app "More assistants" list (D11: shown by name inside the app only, never on the website). */
export const MORE_ASSISTANTS = ["Windsurf", "Antigravity CLI", "LM Studio", "Zed", "Cline", "Continue", "Jan"];

/** Assistants whose install link or bundle has a settings-file fallback. */
const FILE_FALLBACK: string[] = ["cursor", "vscode", "claude-desktop"];

const POLL_MS = 3000;
const POLL_LIMIT = 40;


/**
 * A code block with the app's own copy button: Astryx's built-in CodeBlock copy icon does not
 * take the copy-control hover fill (#ff8a5c with #1d1b16 text, AGENTS.md), so it is turned off.
 */
function CodeWithCopy({ code, language, label }: { code: string; language?: string; label: string }) {
  return (
    <VStack gap={2}>
      <CodeBlock code={code} language={language} hasCopyButton={false} isWrapped />
      <HStack>
        <CopyButton label={label} text={code} />
      </HStack>
    </VStack>
  );
}

/**
 * A Connect or Undo outcome in the UI language (R3-M3): the UI's own sentence for the core's
 * `message_kind`; the core's English text only in the English UI, for an outcome without a kind.
 */
export function connectMessage(result: ConnectResult | null | undefined, copy: Copy, name: string): string | null {
  if (!result) {
    return null;
  }
  const text = kindText(copy, "connect", result.message_kind, { name, path: result.message_path ?? name });
  if (text) {
    return text;
  }
  return copy === catalogs.el ? null : result.message;
}

/** "Show what will change": how Connect reaches the assistant, from the core's method id. */
export function connectHow(method: string | null | undefined, copy: Copy, name: string): string {
  const key = `connectHow_${method ?? ""}` as keyof Copy;
  const template = typeof copy[key] === "string" ? (copy[key] as string) : copy.connectChangeSummary;
  return fill(template, { name });
}

export function assistantName(id: string, copy: Copy): string {
  switch (id) {
    case "claude-code":
    case "claude":
      return copy.connectClaudeCode;
    case "codex":
      return copy.connectCodex;
    case "cursor":
      return copy.connectCursor;
    case "claude-desktop":
      return copy.connectClaudeDesktop;
    case "vscode":
      return copy.connectVsCode;
    default:
      return copy.connectMore;
  }
}

/**
 * Connections log label: the assistant's name when it is one we connect, else the name the
 * assistant sent (the core keeps it to one short line), so two unknown assistants stay apart.
 */
export function logClientName(client: string, copy: Copy): string {
  const known = assistantName(normalizeClientId(client), copy);
  if (known !== copy.connectMore) {
    return known;
  }
  const own = client.replace(/\s+/g, " ").trim().slice(0, 48);
  return own || copy.connectMore;
}

/** Connections log time in the app's language, not the Windows format. */
export function logTime(at: string, language: UiLanguage): string {
  const date = new Date(at);
  if (Number.isNaN(date.getTime())) {
    return at;
  }
  return date.toLocaleString(language === "el" ? "el-GR" : "en-GB", { dateStyle: "medium", timeStyle: "short" });
}

/** Detection rows use the core's ids; Phase 1 called Claude Code "claude". */
export function normalizeClientId(id: string): string {
  return id === "claude" ? "claude-code" : id;
}

function stepHint(id: AssistantId, copy: Copy): string {
  switch (id) {
    case "claude-code":
      return copy.connectHintClaudeCode;
    case "codex":
      return copy.connectHintCodex;
    case "cursor":
      return copy.connectHintCursor;
    case "claude-desktop":
      return copy.connectHintClaudeDesktop;
    case "vscode":
      return copy.connectHintVsCode;
    default:
      return copy.connectHintMore;
  }
}

const GENERIC_SNIPPET = `{
  "mutescroll-library": {
    "command": "%LOCALAPPDATA%\\\\MuteScrollDesktop\\\\bin\\\\mutescroll-desktop-mcp.exe",
    "args": ["stdio", "--managed-by=mutescroll-desktop"]
  }
}`;

type Phase = "idle" | "working" | "waiting" | "seen" | "failed";

export type ClientStatus = "connected" | "repair" | "found" | "missing";

/** One assistant's line: an entry that points at a helper that is gone needs a repair first. */
export function clientStatus(state: { found: boolean; connected: boolean; needsRepair: boolean }): ClientStatus {
  if (state.needsRepair) {
    return "repair";
  }
  if (state.connected) {
    return "connected";
  }
  return state.found ? "found" : "missing";
}

function statusLabel(status: ClientStatus, copy: Copy): string {
  switch (status) {
    case "connected":
      return copy.connectConnected;
    case "repair":
      return copy.connectNeedsRepair;
    case "found":
      return copy.connectFound;
    default:
      return copy.connectMissing;
  }
}

export function Connect() {
  const copy = useCopy();
  const uiLanguage = useUiLanguage();
  const { libraries, refresh } = useLibrary();
  const [selected, setSelected] = useState<AssistantId>("claude-code");
  const [found, setFound] = useState<Record<string, boolean>>({});
  const [connected, setConnected] = useState<Record<string, boolean>>({});
  const [repair, setRepair] = useState<Record<string, boolean>>({});
  const [allowed, setAllowed] = useState(false);
  const [consentOpen, setConsentOpen] = useState(false);
  const [consentLibraries, setConsentLibraries] = useState<string[]>([]);
  const [preview, setPreview] = useState<ConnectPreview | null>(null);
  const [showPreview, setShowPreview] = useState(false);
  const [result, setResult] = useState<ConnectResult | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const [selfTest, setSelfTest] = useState<string | null>(null);
  const [log, setLog] = useState<ConnectionLogEntry[]>([]);
  const [showGeneric, setShowGeneric] = useState(false);
  const [answers, setAnswers] = useState<AssistantsState>({ allowed: false, pending: [], clients: {} });
  const [confirmReplace, setConfirmReplace] = useState(false);

  const name = assistantName(selected, copy);
  const isMore = selected === "more";
  const currentFound = found[selected] ?? false;
  const currentConnected = connected[selected] ?? false;
  const currentStatus = clientStatus({ found: currentFound, connected: currentConnected, needsRepair: repair[selected] ?? false });

  function detect() {
    void invokeCommand<unknown>("connect_detect")
      .then((raw) => {
        const nextFound: Record<string, boolean> = {};
        const nextConnected: Record<string, boolean> = {};
        const nextRepair: Record<string, boolean> = {};
        for (const item of toDetected(raw)) {
          const id = normalizeClientId(item.id);
          nextFound[id] = item.found;
          nextRepair[id] = item.needs_repair === true;
          if (item.connected !== undefined) {
            nextConnected[id] = item.connected;
          }
        }
        setFound(nextFound);
        setRepair(nextRepair);
        setConnected((current) => ({ ...current, ...nextConnected }));
      })
      .catch(() => undefined);
  }

  function loadLog() {
    return invokeCommand<unknown>("connections_log")
      .then((raw) => {
        const entries = toConnectionLog(raw).map((entry) => ({ ...entry, client: normalizeClientId(entry.client) }));
        setLog(entries);
        return entries;
      })
      .catch(() => [] as ConnectionLogEntry[]);
  }

  useEffect(() => {
    detect();
    void loadLog();
    loadAnswers();
    // A new "Allow «X»?" request, or an answer given in the app-wide prompt, refreshes the lists.
    let alive = true;
    let stop: Unlisten | null = null;
    void listenEvent<unknown>(EVENTS.assistantsPending, () => loadAnswers()).then((unlisten) => {
      if (alive) {
        stop = unlisten;
      } else {
        unlisten();
      }
    });
    window.addEventListener(ASSISTANTS_CHANGED, loadAnswers);
    return () => {
      alive = false;
      stop?.();
      window.removeEventListener(ASSISTANTS_CHANGED, loadAnswers);
    };
  }, []);

  function loadAnswers() {
    void invokeCommand<unknown>("assistants_decide_client")
      .then((raw) => {
        const state = toAssistantsState(raw);
        setAnswers(state);
        setAllowed(state.allowed);
      })
      .catch(() => undefined);
  }

  function decide(client: string, allow: boolean) {
    void invokeCommand<unknown>("assistants_decide_client", { client, allow })
      .then((raw) => {
        const state = toAssistantsState(raw);
        setAnswers(state);
        setAllowed(state.allowed);
        window.dispatchEvent(new CustomEvent(ASSISTANTS_CHANGED));
      })
      .catch(() => undefined);
  }

  useEffect(() => {
    setPreview(null);
    setShowPreview(false);
    setResult(null);
    setPhase("idle");
    setSelfTest(null);
  }, [selected]);

  // After Connect, wait for the assistant's first call in the Connections log.
  useEffect(() => {
    if (phase !== "waiting") {
      return;
    }
    let tries = 0;
    const timer = setInterval(() => {
      tries += 1;
      void loadLog().then((entries) => {
        if (entries.some((entry) => entry.client === selected && entry.tool)) {
          setPhase("seen");
        }
      });
      if (tries >= POLL_LIMIT) {
        clearInterval(timer);
      }
    }, POLL_MS);
    return () => clearInterval(timer);
    // loadLog only reads state setters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase, selected]);

  async function loadPreview() {
    try {
      setPreview(toPreview(await invokeCommand<unknown>("connect_preview", { client: selected })));
    } catch (error) {
      setPreview({ summary: errorText(error), snippet: null, path: null, method: null });
    }
  }

  function openConsent() {
    setConsentLibraries(libraries.filter((item) => item.shared).map((item) => item.id));
    setConsentOpen(true);
  }

  async function apply(options: { replace_existing?: boolean; method?: string } = {}) {
    setPhase("working");
    try {
      const outcome = toConnectResult(await invokeCommand<unknown>("connect_apply", { client: selected, ...options }));
      setResult(outcome);
      if (outcome.ok) {
        setConnected((current) => ({ ...current, [selected]: true }));
        setRepair((current) => ({ ...current, [selected]: false }));
        setPhase("waiting");
      } else if (outcome.needs_confirm) {
        setPhase("idle");
        setConfirmReplace(true);
      } else {
        setPhase("failed");
        if (!preview) {
          void loadPreview();
        }
      }
      loadAnswers();
      void refresh();
    } catch (error) {
      setResult({ ok: false, message: errorText(error) || null, snippet: null, needs_restart: false });
      setPhase("failed");
      void loadPreview();
    }
  }

  async function connect() {
    setConsentOpen(false);
    setPhase("working");
    try {
      for (const library of libraries) {
        const shared = consentLibraries.includes(library.id);
        if (shared !== library.shared) {
          await invokeCommand("library_set_shared", { id: library.id, shared });
        }
      }
      await invokeCommand("assistants_set_allowed", { allowed: true });
      setAllowed(true);
    } catch (error) {
      setResult({ ok: false, message: errorText(error) || null, snippet: null, needs_restart: false });
      setPhase("failed");
      return;
    }
    await apply();
  }

  const manualSnippet = result?.snippet ?? preview?.snippet ?? null;
  const sharedNames = libraries.filter((item) => consentLibraries.includes(item.id)).map((item) => item.name);

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.connectTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.connectBody}
      </Text>
      <Switch
        label={copy.connectAllow}
        description={copy.connectAllowBody}
        value={allowed}
        onChange={(checked) => {
          setAllowed(checked);
          void invokeCommand("assistants_set_allowed", { allowed: checked }).catch(() => setAllowed(!checked));
        }}
      />
      <TabList
        value={selected}
        onChange={(value) => {
          if ((ASSISTANT_IDS as string[]).includes(value)) {
            setSelected(value as AssistantId);
          }
        }}
      >
        {ASSISTANT_IDS.map((id) => (
          <Tab key={id} value={id} label={assistantName(id, copy)} />
        ))}
      </TabList>
      {isMore ? (
        <Card padding={4}>
          <VStack gap={3}>
            <Heading level={2}>{copy.connectMore}</Heading>
            <Text as="p">{copy.connectHintMore}</Text>
            <List hasDividers>
              {MORE_ASSISTANTS.map((item) => (
                <ListItem key={item} label={item} description={copy.connectMoreItem} />
              ))}
            </List>
            <Button
              label={showGeneric ? copy.connectHideEntry : copy.connectShowEntry}
              variant="secondary"
              size="lg"
              onClick={() => setShowGeneric((current) => !current)}
            />
            {showGeneric ? <CodeWithCopy code={GENERIC_SNIPPET} language="json" label={copy.connectCopyCode} /> : null}
          </VStack>
        </Card>
      ) : (
        <Card padding={4}>
          <VStack gap={4}>
            <HStack gap={2} vAlign="center" wrap="wrap">
              <StatusDot
                variant={currentStatus === "repair" ? "warning" : currentStatus === "missing" ? "neutral" : "success"}
                label={statusLabel(currentStatus, copy)}
              />
              <Text>{statusLabel(currentStatus, copy)}</Text>
            </HStack>
            {currentStatus === "repair" ? (
              <Banner
                status="warning"
                title={copy.connectNeedsRepair}
                description={fill(copy.connectNeedsRepairBody, { name })}
                endContent={
                  <Button
                    label={copy.connectStep1}
                    variant="primary"
                    isLoading={phase === "working"}
                    onClick={openConsent}
                  />
                }
              />
            ) : null}
            <Text as="p" color="secondary">
              {stepHint(selected, copy)}
            </Text>
            <VStack gap={3}>
              <Heading level={2}>1. {copy.connectStep1}</Heading>
              <HStack gap={3} wrap="wrap">
                <Button
                  label={copy.connectStep1}
                  variant="primary"
                  size="lg"
                  isLoading={phase === "working"}
                  onClick={openConsent}
                />
                <Button
                  label={showPreview ? copy.connectHideChange : copy.connectShowChange}
                  variant="secondary"
                  size="lg"
                  onClick={() => {
                    const next = !showPreview;
                    setShowPreview(next);
                    if (next && !preview) {
                      void loadPreview();
                    }
                  }}
                />
              </HStack>
              {showPreview && preview ? (
                <VStack gap={2}>
                  <Text as="p" color="secondary">
                    {preview.method ? connectHow(preview.method, copy, name) : preview.summary || fill(copy.connectChangeSummary, { name })}
                  </Text>
                  {preview.path ? <Text type="code">{preview.path}</Text> : null}
                  {preview.snippet ? <CodeWithCopy code={preview.snippet} label={copy.connectCopyCode} /> : null}
                  {preview.url && preview.method === "deeplink" ? (
                    <VStack gap={2}>
                      <Text as="p" color="secondary">
                        {fill(copy.connectOpensLink, { name })}
                      </Text>
                      <CodeWithCopy code={preview.url} label={copy.connectCopyCode} />
                    </VStack>
                  ) : null}
                  {preview.after ? (
                    <Collapsible trigger={copy.connectFileAfter} defaultIsOpen={false}>
                      <CodeWithCopy code={preview.after} label={copy.connectCopyCode} />
                    </Collapsible>
                  ) : null}
                </VStack>
              ) : null}
              {result?.ok ? (
                <Banner
                  status="success"
                  title={fill(copy.connectDone, { name })}
                  description={connectMessage(result, copy, name) ?? (result.needs_restart ? fill(copy.connectRestart, { name }) : undefined)}
                />
              ) : null}
              {phase === "failed" ? (
                <Banner
                  status="error"
                  title={fill(copy.connectFailed, { name })}
                  description={connectMessage(result, copy, name) ?? undefined}
                />
              ) : null}
            </VStack>
            <VStack gap={2}>
              <Heading level={2}>2. {copy.connectStep2}</Heading>
              <Text as="p" color="secondary">
                {phase === "waiting"
                  ? fill(copy.connectWaiting, { name })
                  : phase === "seen"
                    ? fill(copy.connectSeen, { name })
                    : copy.connectStep2Body}
              </Text>
            </VStack>
            <VStack gap={2}>
              <Heading level={2}>3. {copy.connectStep3}</Heading>
              <Text as="p">
                {copy.connectTryLabel}: {copy.connectTry}
              </Text>
              <HStack gap={3}>
                <CopyButton label={copy.connectCopyPrompt} text={copy.connectTry} size="lg" />
              </HStack>
            </VStack>
          </VStack>
        </Card>
      )}
      {!isMore ? (
        <VStack gap={3}>
          <Heading level={2}>{copy.connectWrong}</Heading>
          <Text as="p" color="secondary">
            {copy.connectWrongBody}
          </Text>
          <HStack gap={3} wrap="wrap">
            <Button
              label={copy.connectSelfTest}
              variant="secondary"
              size="lg"
              onClick={() => {
                void invokeCommand<unknown>("connect_selftest")
                  .then((raw) => {
                    const outcome = toSelfTest(raw);
                    setSelfTest(
                      outcome.ok
                        ? [copy.connectSelfTestOk, ...outcome.notes].join(" ")
                        : [copy.connectSelfTestWait, ...outcome.notes].join(" "),
                    );
                  })
                  .catch(() => setSelfTest(copy.connectSelfTestWait));
              }}
            />
            {currentConnected ? (
              <Button
                label={copy.connectUndo}
                variant="secondary"
                size="lg"
                onClick={() => {
                  void invokeCommand<unknown>("connect_remove", { client: selected })
                    .then((raw) => {
                      const outcome = toConnectResult(raw);
                      if (!outcome.ok) {
                        setResult(outcome);
                        setPhase("failed");
                        return;
                      }
                      setConnected((current) => ({ ...current, [selected]: false }));
                      setResult(null);
                      setPhase("idle");
                      detect();
                    })
                    .catch((error) => {
                      setResult({ ok: false, message: errorText(error) || null, snippet: null, needs_restart: false });
                      setPhase("failed");
                    });
                }}
              />
            ) : null}
          </HStack>
          {selfTest ? <Text as="p">{selfTest}</Text> : null}
          {phase === "failed" && FILE_FALLBACK.includes(selected) ? (
            <HStack gap={3}>
              <Button
                label={copy.connectUseFile}
                variant="secondary"
                size="lg"
                onClick={() => {
                  void apply({ method: "file" });
                }}
              />
            </HStack>
          ) : null}
          {phase === "failed" && manualSnippet ? (
            <VStack gap={2}>
              <Text as="p">{fill(copy.connectManual, { name })}</Text>
              <CodeWithCopy code={manualSnippet} label={copy.connectCopyCode} />
            </VStack>
          ) : null}
        </VStack>
      ) : null}
      <VStack gap={2}>
        <Heading level={2}>{copy.connectOnlineTitle}</Heading>
        <Text as="p" color="secondary">
          {copy.connectOnlineBody}
        </Text>
      </VStack>
      {answers.pending.length > 0 ? (
        <VStack gap={2}>
          <Heading level={2}>{copy.connectPendingTitle}</Heading>
          <List hasDividers>
            {answers.pending.map((client) => (
              <ListItem
                key={client}
                label={fill(copy.connectPendingAsk, { name: client })}
                endContent={
                  <HStack gap={2}>
                    <Button label={copy.connectAllowOne} variant="primary" onClick={() => decide(client, true)} />
                    <Button label={copy.connectDenyOne} variant="secondary" onClick={() => decide(client, false)} />
                  </HStack>
                }
              />
            ))}
          </List>
        </VStack>
      ) : null}
      {Object.keys(answers.clients).length > 0 ? (
        <VStack gap={2}>
          <Heading level={2}>{copy.connectAnswersTitle}</Heading>
          <List hasDividers>
            {Object.entries(answers.clients).map(([client, allow]) => (
              <ListItem
                key={client}
                label={client}
                description={allow ? copy.connectAnswerAllowed : copy.connectAnswerDenied}
                endContent={
                  <Button
                    label={allow ? copy.connectDenyOne : copy.connectAllowOne}
                    variant="secondary"
                    onClick={() => decide(client, !allow)}
                  />
                }
              />
            ))}
          </List>
        </VStack>
      ) : null}
      <VStack gap={2}>
        <Heading level={2}>{copy.connectLogTitle}</Heading>
        {log.length === 0 ? (
          <Text as="p" color="secondary">
            {copy.connectLogEmpty}
          </Text>
        ) : (
          <List hasDividers>
            {log.slice(0, 30).map((entry, index) => (
              <ListItem
                key={`${entry.client}-${entry.at ?? index}-${index}`}
                label={`${logClientName(entry.client, copy)}${entry.tool ? ` · ${entry.tool}` : ""}`}
                description={[
                  entry.at ? logTime(entry.at, uiLanguage) : null,
                  entry.query_len != null ? fill(copy.connectLogLength, { count: entry.query_len }) : null,
                  entry.allowed === false ? copy.connectLogDenied : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              />
            ))}
          </List>
        )}
      </VStack>
      <Dialog isOpen={consentOpen} onOpenChange={setConsentOpen} purpose="form">
        <Layout
          header={<DialogHeader title={fill(copy.connectConsentTitle, { name })} onOpenChange={setConsentOpen} />}
          content={
            <LayoutContent>
              <VStack gap={3}>
                {libraries.length > 0 ? (
                  <CheckboxList
                    label={fill(copy.connectConsentList, { name })}
                    value={consentLibraries}
                    onChange={setConsentLibraries}
                  >
                    {libraries.map((library) => (
                      <CheckboxListItem key={library.id} value={library.id} label={library.name} />
                    ))}
                  </CheckboxList>
                ) : (
                  <Text as="p">{copy.connectConsentNoLibraries}</Text>
                )}
                <Text as="p">{copy.connectConsent}</Text>
                {sharedNames.length === 0 && libraries.length > 0 ? (
                  <Text as="p" color="secondary">
                    {copy.connectConsentNone}
                  </Text>
                ) : null}
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.connectConfirm}
                  variant="primary"
                  size="lg"
                  onClick={() => {
                    void connect();
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={() => setConsentOpen(false)} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
      <AlertDialog
        isOpen={confirmReplace}
        onOpenChange={setConfirmReplace}
        title={fill(copy.connectReplaceTitle, { name })}
        description={connectMessage(result, copy, name) ?? fill(copy.connectReplaceBody, { name })}
        actionLabel={copy.connectReplace}
        cancelLabel={copy.connectCancel}
        onAction={() => {
          setConfirmReplace(false);
          void apply({ replace_existing: true });
        }}
      />
    </VStack>
  );
}
