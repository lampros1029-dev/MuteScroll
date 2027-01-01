/**
 * Components download panel (ULTRAPLAN 6.7): a Windows-style downloads list on
 * the MuteScroll stage. Rows and live progress come from the shared
 * components store (`components_list` plus `components://progress`).
 */
import { useEffect, useState } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { List, ListItem } from "@astryxdesign/core/List";
import { MoreMenu } from "@astryxdesign/core/MoreMenu";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { Selector } from "@astryxdesign/core/Selector";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Heading, Text } from "@astryxdesign/core/Text";
import type { DropdownMenuOption } from "@astryxdesign/core/DropdownMenu";
import { fill as fillCopy, useCopy, type Copy } from "../../copy";
import { inTauri, invokeCommand, invokeOptional } from "../../ipc/client";
import { notifySettingsChanged, useSettingsView } from "../SafeModeBanner";
import { downloadLimitOptions, downloadLimitPatch } from "./Settings";
import {
  canRemove,
  meteredBytes,
  meteredRows,
  nothingMoving,
  isResumable,
  isUnusable,
  readyWithoutRanking,
  rowActions,
  rowDetails,
  rowName,
  rowPurpose,
  setupStarted,
  statusText,
  statusTone,
  type ComponentRow,
  type RowAction,
} from "../shell/components-model";
import { useComponents, type ComponentCommand } from "../shell/components-store";
import { formatAbout, formatBytes } from "../shell/format";
import { bytesBeforeAnswers, componentsDrive, toHardwareProbe, type HardwareProbe } from "../shell/hardware";
import { StagePanel } from "../shell/stage";
import { fill, useShellStrings, type ShellStrings } from "../shell/strings";
import { useUiLanguage, type UiLanguage } from "../theme";

const COPIED_MS = 2200;

const ACTION_COMMAND: Record<RowAction, ComponentCommand> = {
  start: "components_start",
  pause: "components_pause",
  resume: "components_resume",
  cancel: "components_cancel",
  retry: "components_start",
  // Handled on the screen: "Choose drive" moves the files, "online" turns offline mode off.
  move: "components_start",
  online: "components_start",
  // Handled on the screen: "Download now" on a metered connection (group RT).
  metered: "components_start",
};

function actionLabel(action: RowAction, s: ShellStrings, copy: Copy): string {
  switch (action) {
    case "start":
      return s.acDownload;
    case "pause":
      return s.acPause;
    case "resume":
      return s.acResume;
    case "cancel":
      return s.acCancel;
    case "retry":
      return s.acRetry;
    case "move":
      return s.acChooseDrive;
    case "online":
      return s.compTurnOnline;
    case "metered":
      return copy.meteredNow;
  }
}

/** Header line: "Setting up · 1.1 of 4.4 GB · about 3 min left" (time only once measured). */
export function headerLine(
  rows: ComponentRow[],
  summary: ReturnType<typeof useComponents>["summary"],
  s: ShellStrings,
  language: UiLanguage,
): string {
  if (summary.allReady) {
    return s.compReady;
  }
  if (readyWithoutRanking(rows)) {
    return summary.answersPossible ? s.obAllReady : s.statusSearchReady;
  }
  const started = setupStarted(rows);
  if (!started && !summary.answersPossible) {
    return fill(s.obSearchAfter, { size: formatBytes(summary.remaining, language) });
  }
  if (!started) {
    return fill(s.obChatAfter, { size: formatBytes(bytesBeforeAnswers(rows), language) });
  }
  const amounts = {
    received: formatBytes(summary.received, language),
    total: formatBytes(summary.total, language),
  };
  // Nothing moves while every unfinished row is paused: say so instead of "Setting up".
  const parts = [fill(nothingMoving(rows) ? s.compPausedHeader : s.compSetup, amounts)];
  if (summary.etaSecs !== null) {
    parts.push(fill(s.compLeft, { about: formatAbout(summary.etaSecs, language) }));
  }
  return parts.join(" · ");
}

/** "Show in folder" opens the row's own folder: the answer engine's, or the model files'. */
export function folderNameFor(row: ComponentRow): "runtime" | "model-files" {
  return row.role === "runtime" ? "runtime" : "model-files";
}

/** "Copy source address": the file's real download address, else its host. */
export function sourceAddress(row: ComponentRow): string | null {
  if (row.url) {
    return row.url;
  }
  if (!row.sourceHost) {
    return null;
  }
  return /^https?:\/\//.test(row.sourceHost) ? row.sourceHost : `https://${row.sourceHost}`;
}

export function Components() {
  const s = useShellStrings();
  const copy = useCopy();
  const language = useUiLanguage();
  const settings = useSettingsView();
  const offline = settings?.offline === true;
  const { rows, summary, loaded, error, run, pauseAll, resumeAll, startMany, moveTo, importFile, clearError } =
    useComponents();
  const [probe, setProbe] = useState<HardwareProbe | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [removing, setRemoving] = useState<ComponentRow | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void invokeCommand<unknown>("system_probe")
      .then((raw) => {
        if (!cancelled) {
          setProbe(toHardwareProbe(raw));
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [rows.length]);

  useEffect(() => {
    if (!copiedId) {
      return;
    }
    const timer = window.setTimeout(() => setCopiedId(null), COPIED_MS);
    return () => window.clearTimeout(timer);
  }, [copiedId]);

  const drive = componentsDrive(rows);
  const free = probe?.freeDiskBytes ?? null;
  const notReady = rows.filter((row) => row.status !== "ready" && !isUnusable(row));
  const canPause = rows.some((row) => row.status === "downloading" || row.status === "waiting");
  const canResume = rows.some(isResumable);
  const canStart = !canPause && notReady.some((row) => row.status === "queued");

  async function verify(row: ComponentRow) {
    const ok = await run("components_verify", row.id);
    if (ok) {
      setNotice(fill(s.compVerified, { name: rowName(row, s, language) }));
    }
  }

  // The window has no dialog JavaScript API (capabilities): the core opens the file and
  // folder dialogs itself when no path is given. The browser preview has neither.
  async function importFor(row: ComponentRow) {
    if (!inTauri()) {
      setNotice(s.compNeedsApp);
      return;
    }
    if (await importFile(row.id, null)) {
      setNotice(fill(s.compImported, { name: rowName(row, s, language) }));
    }
  }

  async function goOnline() {
    try {
      await invokeCommand("settings_set", { offline: false });
      notifySettingsChanged();
    } catch {
      // The Settings screen shows the same switch.
    }
  }

  function act(action: RowAction, row: ComponentRow) {
    if (action === "move") {
      void move();
    } else if (action === "online") {
      void goOnline();
    } else if (action === "metered") {
      void allowMetered();
    } else {
      void run(ACTION_COMMAND[action], row.id);
    }
  }

  /** "Download now" on a metered connection: every row that waited for it starts (group RT). */
  async function allowMetered() {
    try {
      await invokeOptional("components_allow_metered");
    } catch {
      // The rows keep waiting; the banner stays.
    }
  }

  async function move() {
    if (!inTauri()) {
      setNotice(s.compNeedsApp);
      return;
    }
    const folder = await moveTo(null);
    if (folder) {
      setNotice(fill(s.compMoved, { path: folder }));
    }
  }

  function menuFor(row: ComponentRow): DropdownMenuOption[] {
    const name = rowName(row, s, language);
    const items: DropdownMenuOption[] = [];
    if (row.status === "ready") {
      items.push({ id: "verify", label: s.acVerify, onClick: () => void verify(row) });
    } else {
      items.push({ id: "import", label: s.compImport, onClick: () => void importFor(row) });
    }
    if (canRemove(row)) {
      items.push({
        id: "remove",
        label: fill(s.acRemove, { size: formatBytes(row.received || row.total, language) }),
        onClick: () => setRemoving(row),
      });
    }
    if (row.folder) {
      items.push({
        id: "folder",
        label: s.acShowFolder,
        onClick: () =>
          void invokeCommand("open_external", { url: null, folder: folderNameFor(row) }).catch(
            () => undefined,
          ),
      });
    }
    const address = sourceAddress(row);
    if (address) {
      items.push({
        id: "source",
        label: s.acCopySource,
        onClick: () => {
          void navigator.clipboard
            ?.writeText(address)
            .then(() => setCopiedId(row.id))
            .catch(() => undefined);
        },
      });
    }
    return items.length > 0 ? items : [{ id: "none", label: name, isDisabled: true }];
  }

  return (
    <VStack gap={5}>
      <VStack gap={2}>
        <Heading level={1}>{s.compTitle}</Heading>
        <Text as="p" color="secondary">
          {summary.answersPossible ? s.compBody : s.homeChatbotSmallPc}
        </Text>
      </VStack>

      <StagePanel>
        <VStack gap={4}>
          <HStack gap={3} vAlign="center" wrap="wrap">
            <StackItem size="fill">
              <Text weight="semibold" aria-live="polite">
                {headerLine(rows, summary, s, language)}
              </Text>
            </StackItem>
            {canPause ? (
              <Button label={s.compPauseAll} variant="secondary" onClick={() => void pauseAll()} />
            ) : null}
            {canResume ? (
              <Button label={s.compResumeAll} variant="primary" onClick={() => void resumeAll()} />
            ) : null}
            {canStart ? (
              <Button
                label={s.compStartAll}
                variant="primary"
                onClick={() => void startMany(notReady.map((row) => row.id))}
              />
            ) : null}
          </HStack>
          <ProgressBar
            label={s.compOverall}
            isLabelHidden
            value={summary.allReady ? 100 : summary.percent}
            variant={summary.allReady ? "success" : "neutral"}
            hasValueLabel
          />
          <HStack gap={3} vAlign="center" wrap="wrap">
            <StackItem size="fill">
              {free !== null ? (
                <Text type="supporting" color="secondary">
                  {fill(s.compDrive, { drive: drive ?? "C:", free: formatBytes(free, language) })}
                </Text>
              ) : null}
            </StackItem>
            {settings && settings.downloadLimitBps !== undefined ? (
              <Selector
                label={s.compSpeed}
                size="sm"
                options={downloadLimitOptions(settings.downloadLimitBps, copy)}
                value={String(settings.downloadLimitBps ?? 0)}
                onChange={(value) => {
                  if (typeof value === "string") {
                    void invokeCommand("settings_set", downloadLimitPatch(value))
                      .then(() => notifySettingsChanged())
                      .catch(() => undefined);
                  }
                }}
              />
            ) : null}
            <Button label={s.compMove} variant="ghost" size="sm" onClick={() => void move()} />
          </HStack>
        </VStack>
      </StagePanel>

      {offline ? (
        <Banner
          status="warning"
          title={s.compOfflineMode}
          endContent={<Button label={s.compTurnOnline} variant="secondary" onClick={() => void goOnline()} />}
        />
      ) : meteredRows(rows).length > 0 ? (
        <MeteredPrompt rows={rows} />
      ) : summary.anyWaiting ? (
        <Banner status="warning" title={s.compOffline} />
      ) : null}
      {notice ? (
        <Banner status="success" title={notice} isDismissable onDismiss={() => setNotice(null)} dismissLabel={s.close} />
      ) : null}
      {error ? (
        <Banner status="error" title={error} isDismissable onDismiss={clearError} dismissLabel={s.close} />
      ) : null}

      {loaded && rows.length === 0 ? (
        <EmptyState title={s.compEmpty} headingLevel={2} />
      ) : (
        <Card padding={2}>
          <List hasDividers>
            {rows.map((row) => {
              const name = rowName(row, s, language);
              const purpose = rowPurpose(row, s, language);
              const details = rowDetails(row, s, language);
              const label = statusText(row, s, language);
              return (
                <ListItem
                  key={row.id}
                  label={name}
                  description={
                    <VStack gap={2}>
                      {purpose ? <Text color="secondary">{purpose}</Text> : null}
                      {details ? (
                        <Text type="supporting" color="secondary">
                          {details}
                        </Text>
                      ) : null}
                      <HStack gap={2} vAlign="center">
                        <StatusDot variant={statusTone(row.status)} label={label} />
                        <Text type="supporting" hasTabularNumbers>
                          {copiedId === row.id ? `${label} · ${s.copied}` : label}
                        </Text>
                      </HStack>
                      {row.status !== "ready" ? (
                        <ProgressBar
                          label={fill(s.compRowProgress, { name })}
                          isLabelHidden
                          value={row.progress}
                          variant={row.status === "failed" ? "error" : "neutral"}
                          isIndeterminate={row.status === "verifying"}
                        />
                      ) : null}
                    </VStack>
                  }
                  endContent={
                    // At least this wide, so the row's bar does not shift when Pause becomes Resume;
                    // long labels ("Turn off offline mode" in most languages) get more, then wrap.
                    <HStack gap={2} vAlign="center" hAlign="end" style={{ minWidth: "17rem" }}>
                      <HStack gap={2} hAlign="end" wrap="wrap" maxWidth="20rem">
                        {rowActions(row).map((action) => (
                          <Button
                            key={action}
                            label={actionLabel(action, s, copy)}
                            variant={action === "start" || action === "resume" || action === "retry" ? "primary" : "secondary"}
                            onClick={() => act(action, row)}
                          />
                        ))}
                      </HStack>
                      <MoreMenu label={fill(s.compMoreActions, { name })} items={menuFor(row)} />
                    </HStack>
                  }
                />
              );
            })}
          </List>
        </Card>
      )}

      <VStack gap={1}>
        <Text type="supporting" color="secondary">
          {s.compBackground}
        </Text>
        <Text type="supporting" color="secondary">
          {s.compImportBody}
        </Text>
      </VStack>

      <AlertDialog
        isOpen={removing !== null}
        onOpenChange={(open) => {
          if (!open) {
            setRemoving(null);
          }
        }}
        title={removing ? fill(s.compRemoveTitle, { name: rowName(removing, s, language) }) : ""}
        description={
          removing
            ? fill(s.compRemoveBody, { size: formatBytes(removing.received || removing.total, language) })
            : ""
        }
        cancelLabel={s.cancel}
        actionLabel={s.acRemoveShort}
        actionVariant="destructive"
        onAction={() => {
          const row = removing;
          setRemoving(null);
          if (row) {
            void run("components_remove", row.id);
          }
        }}
      />
    </VStack>
  );
}

/**
 * "This connection is metered. Download 1.6 GB now?" (ULTRAPLAN 6.9): shown while a download
 * waits because Windows says the connection is metered and Settings asks first. "Wait for
 * Wi-Fi" just hides it; the rows start by themselves on an unmetered connection.
 */
/**
 * "Download 1.5 GB now, or wait for Wi-Fi?" on a metered connection (group RT holds every
 * download). The answer is kept in the components store for the session, so the question does
 * not come back on every screen (UX3-10).
 */
export function MeteredPrompt({ rows }: { rows: ComponentRow[] }) {
  const copy = useCopy();
  const language = useUiLanguage();
  const { meteredDeferred, deferMetered, allowMetered } = useComponents();
  if (meteredRows(rows).length === 0) {
    return null;
  }
  if (meteredDeferred) {
    return (
      <Banner
        status="info"
        title={copy.meteredWaiting}
        endContent={<Button label={copy.meteredNow} variant="secondary" onClick={() => void allowMetered()} />}
      />
    );
  }
  return (
    <Banner
      status="warning"
      title={copy.meteredTitle}
      description={fillCopy(copy.meteredBody, { size: formatBytes(meteredBytes(rows), language) })}
      endContent={
        <HStack gap={2}>
          <Button label={copy.meteredNow} variant="primary" onClick={() => void allowMetered()} />
          <Button label={copy.meteredWait} variant="secondary" onClick={deferMetered} />
        </HStack>
      }
    />
  );
}
