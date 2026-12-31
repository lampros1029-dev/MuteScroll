import { useEffect, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Link } from "@astryxdesign/core/Link";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Heading, Text } from "@astryxdesign/core/Text";
import { toChatTurns } from "../../ipc/adapters";
import type { ChatTurn } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { useLibrary } from "../library";
import { SafeModeBanner, useSettingsView } from "../SafeModeBanner";
import { useComponents } from "../shell/components-store";
import type { PanelSummary } from "../shell/components-model";
import { fill, useShellStrings, type ShellStrings } from "../shell/strings";
import { MeteredPrompt } from "./Components";

const MORE_TRANSCRIPTS_URL = "https://mutescroll.xyz/try";
const RECENT_LIMIT = 5;

type HomeProps = {
  onAdd: () => void;
  onSearch: () => void;
  onAsk: () => void;
  onConnect?: () => void;
  onComponents?: () => void;
  onOpen: (id: string) => void;
  /** Opens Repair from the safe-mode banner. */
  onRepair?: () => void;
};

type Readiness = {
  status: "success" | "info" | "warning";
  title: string;
};

/** The chatbot line on Home (1.3 step 7, 6.9 "Model downloading"). */
export function chatbotReadiness(summary: PanelSummary, hasRows: boolean, s: ShellStrings): Readiness | null {
  if (!hasRows) {
    return null;
  }
  if (!summary.answersPossible) {
    return { status: "info", title: s.homeChatbotSmallPc };
  }
  if (summary.chatReady) {
    return { status: "success", title: s.homeChatbotReady };
  }
  if (summary.chatStatus === "failed") {
    return { status: "warning", title: s.homeChatbotFailed };
  }
  if (summary.chatStatus === "paused") {
    return { status: "warning", title: s.homeChatbotPaused };
  }
  if (summary.answersMetered) {
    return { status: "warning", title: s.homeChatbotMetered };
  }
  if (summary.chatStatus === "verifying") {
    return { status: "info", title: s.homeChatbotVerifying };
  }
  if (summary.chatStatus === "downloading" || summary.answersBusy) {
    return {
      status: "info",
      title: fill(s.homeChatbotGettingReady, { pct: summary.chatPercent ?? summary.percent }),
    };
  }
  return { status: "info", title: s.homeChatbotNeedsDownload };
}

export function Home({ onAdd, onSearch, onAsk, onConnect, onComponents, onOpen, onRepair }: HomeProps) {
  const s = useShellStrings();
  const settings = useSettingsView();
  const { transcripts, hasTranscripts, loadSample, busy } = useLibrary();
  const { rows, summary } = useComponents();
  const [chats, setChats] = useState<ChatTurn[]>([]);

  useEffect(() => {
    let cancelled = false;
    void invokeCommand<unknown>("chat_list")
      .then((raw) => {
        if (!cancelled) {
          setChats(toChatTurns(raw));
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  const readiness = chatbotReadiness(summary, rows.length > 0, s);
  const recent = transcripts.slice(-RECENT_LIMIT).reverse();
  const hasSample = transcripts.some((item) => item.is_sample || /^sample/i.test(item.id));
  const lastQuestions = chats.slice(-3).reverse();

  return (
    <VStack gap={6}>
      <VStack gap={2}>
        <Heading level={1}>{s.homeTitle}</Heading>
        <Text as="p">{s.homeBody}</Text>
        <Text as="p" color="secondary">
          {s.privacy}
        </Text>
      </VStack>

      <SafeModeBanner view={settings} onRepair={onRepair} />

      {/* On a metered connection Home asks the same question as Components (UX3-02). */}
      {summary.anyMetered ? <MeteredPrompt rows={rows} /> : null}
      {readiness ? (
        <Banner
          status={readiness.status}
          title={readiness.title}
          endContent={
            !summary.chatReady && summary.answersPossible && onComponents ? (
              <Button label={s.homeShowDownloads} variant="secondary" onClick={onComponents} />
            ) : undefined
          }
        />
      ) : null}

      <HStack gap={3} wrap="wrap">
        <Button label={s.homeAdd} variant="primary" size="lg" onClick={onAdd} />
        {!hasSample ? (
          <Button
            label={s.homeSample}
            variant="secondary"
            size="lg"
            isLoading={busy}
            onClick={() => {
              void loadSample();
            }}
          />
        ) : null}
      </HStack>

      {hasTranscripts ? (
        <VStack gap={4}>
          <List header={s.homeRecent} hasDividers>
            {recent.map((item) => (
              <ListItem
                key={item.id}
                label={item.title}
                onClick={() => onOpen(item.id)}
              />
            ))}
          </List>
          {transcripts.length > RECENT_LIMIT ? (
            <Text type="supporting" color="secondary">
              {fill(s.homeMore, { n: transcripts.length - RECENT_LIMIT })}
            </Text>
          ) : null}
          <HStack gap={3} wrap="wrap">
            <Button label={s.homeSearch} variant="secondary" size="lg" onClick={onSearch} />
            <Button label={s.homeAsk} variant="secondary" size="lg" onClick={onAsk} />
          </HStack>
        </VStack>
      ) : (
        <EmptyState title={s.homeEmptyTitle} description={s.homeEmptyBody} headingLevel={2} />
      )}

      {lastQuestions.length > 0 ? (
        <List header={s.homeContinue} hasDividers>
          {lastQuestions.map((turn, index) => (
            <ListItem key={turn.id ?? `${turn.question}-${index}`} label={turn.question} onClick={onAsk} />
          ))}
        </List>
      ) : null}

      {lastQuestions.length > 0 && onConnect ? (
        <Card padding={5}>
          <VStack gap={3}>
            <Heading level={2}>{s.homeConnectTitle}</Heading>
            <Text as="p" color="secondary">
              {s.homeConnectBody}
            </Text>
            <HStack>
              <Button label={s.homeConnectAction} variant="secondary" size="lg" onClick={onConnect} />
            </HStack>
          </VStack>
        </Card>
      ) : null}

      <VStack gap={2}>
        <Link
          isStandalone
          onClick={() => {
            void invokeCommand("open_external", { url: MORE_TRANSCRIPTS_URL }).catch(() => undefined);
          }}
        >
          {s.homeGetMore}
        </Link>
        <Text type="supporting" color="secondary">
          {s.homePalette}
        </Text>
      </VStack>
    </VStack>
  );
}
