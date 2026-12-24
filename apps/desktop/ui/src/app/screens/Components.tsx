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
import { HStack, StackItem, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Heading, Text } from "@astryxdesign/core/Text";
import type { DropdownMenuOption } from "@astryxdesign/core/DropdownMenu";
import { inTauri, invokeCommand } from "../../ipc/client";
import {
  canRemove,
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
import { componentsDrive, setupPlans, toHardwareProbe, type HardwareProbe } from "../shell/hardware";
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
};

function actionLabel(action: RowAction, s: ShellStrings): string {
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
  const started = setupStarted(rows);
  if (!started) {
    const plans = setupPlans(rows);
    return fill(s.obChatAfter, { size: formatBytes(plans.smaller.bytes, language) });
  }
  const parts = [
    fill(s.compSetup, {
      received: formatBytes(summary.received, language),
      total: formatBytes(summary.total, language),
    }),
  ];
  if (summary.etaSecs !== null) {
    parts.push(fill(s.compLeft, { about: formatAbout(summary.etaSecs, language) }));
  }
  return parts.join(" · ");
}

export function Components() {
  const s = useShellStrings();
  const language = useUiLanguage();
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
  const notReady = rows.filter((row) => row.status !== "ready");
  const canPause = rows.some((row) => row.status === "downloading" || row.status === "waiting");
  const canResume = rows.some((row) => row.status === "paused" || row.status === "failed");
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
          void invokeCommand("open_external", { url: null, folder: "models" }).catch(
            () => undefined,
          ),
      });
    }
    if (row.sourceHost) {
      const host = row.sourceHost;
      items.push({
        id: "source",
        label: s.acCopySource,
        onClick: () => {
          void navigator.clipboard
            ?.writeText(/^https?:\/\//.test(host) ? host : `https://${host}`)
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
          {s.compBody}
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
            <Button label={s.compMove} variant="ghost" size="sm" onClick={() => void move()} />
          </HStack>
        </VStack>
      </StagePanel>

      {summary.anyWaiting ? <Banner status="warning" title={s.compOffline} /> : null}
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
                          isIndeterminate={row.status === "verifying"}
                        />
                      ) : null}
                    </VStack>
                  }
                  endContent={
                    <HStack gap={2} vAlign="center">
                      {rowActions(row).map((action) => (
                        <Button
                          key={action}
                          label={actionLabel(action, s)}
                          variant={action === "start" || action === "resume" || action === "retry" ? "primary" : "secondary"}
                          onClick={() => void run(ACTION_COMMAND[action], row.id)}
                        />
                      ))}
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
