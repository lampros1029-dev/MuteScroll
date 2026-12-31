/**
 * Repair / Safe mode (ULTRAPLAN 6.2, 7.7). Every action runs on this PC.
 * Destructive ones (reset, restore) ask first.
 */
import { useState } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { useAnnounce } from "@astryxdesign/core/hooks";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { List, ListItem } from "@astryxdesign/core/List";
import { VStack } from "@astryxdesign/core/Stack";
import { Heading, Text } from "@astryxdesign/core/Text";
import { copyFor, fill as fillCopy, useCopy, type Copy } from "../../copy";
import { kindText } from "../../copy/kinds";
import type { CommandName, OptionalCommandName, RepairOutcome } from "../../ipc/bindings";
import { errorText, invokeCommand, invokeOptional } from "../../ipc/client";
import { isLanguage } from "../../languages";
import { formatBytes } from "../shell/format";
import { fill, shellCatalogs, useShellStrings, type ShellKey, type ShellStrings } from "../shell/strings";
import { isThemeMode, saveLanguage, saveTheme, useUiLanguage, type ThemeMode, type UiLanguage } from "../theme";
import { useUpdateStatus } from "../Updates";
import { verifyResultHealthy } from "./Splash";

type RepairAction = {
  command: CommandName;
  label: ShellKey;
  body: ShellKey;
  confirm?: { title: ShellKey; body: ShellKey; action: ShellKey };
};

export const REPAIR_ACTIONS: readonly RepairAction[] = [
  { command: "repair_verify", label: "repVerify", body: "repVerifyBody" },
  { command: "repair_safe_mode", label: "repSafe", body: "repSafeBody" },
  { command: "repair_rebuild_index", label: "repRebuild", body: "repRebuildBody" },
  {
    command: "repair_restore_backup",
    label: "repRestore",
    body: "repRestoreBody",
    confirm: { title: "repConfirmRestore", body: "repConfirmRestoreBody", action: "repRestoreAction" },
  },
  {
    command: "repair_reset_settings",
    label: "repReset",
    body: "repResetBody",
    confirm: { title: "repConfirmReset", body: "repResetBody", action: "repResetAction" },
  },
];

type Outcome = { ok: boolean; text: string };

/** The newer Repair actions (ULTRAPLAN 6.2): they return a `RepairOutcome` with a kind. */
export type FileAction = "repair_remove_models" | "repair_move_data" | "repair_reinstall_previous";

export const FILE_ACTIONS: readonly FileAction[] = ["repair_remove_models", "repair_move_data", "repair_reinstall_previous"];

/** What a `RepairOutcome` means for the person, in the UI language. */
export function repairOutcomeText(
  action: FileAction,
  outcome: RepairOutcome | null | undefined,
  copy: Copy,
  language: UiLanguage,
): Outcome | null {
  if (!outcome || outcome.cancelled) {
    return null;
  }
  if (!outcome.ok) {
    return { ok: false, text: kindText(copy, "repair", outcome.kind ?? "io") ?? copy.k_repair_io };
  }
  if (outcome.kind) {
    return { ok: true, text: kindText(copy, "repair", outcome.kind) ?? copy.k_repair_restarting };
  }
  if (action === "repair_remove_models") {
    return {
      ok: true,
      text: fillCopy(copy.repRemovedModels, {
        names: removedNames(outcome, language),
        size: formatBytes(outcome.bytes ?? 0, language),
      }),
    };
  }
  return { ok: true, text: fillCopy(copy.repConfirmReinstallBody, { version: outcome.detail ?? "" }) };
}

/** The removed models in the UI language: the core sends role kinds, never English names (UX3-06). */
export function removedNames(outcome: RepairOutcome, language: UiLanguage): string {
  const s = shellCatalogs[language];
  const names: Record<string, string> = {
    runtime: s.roleRuntime,
    embed: s.roleEmbed,
    chat: s.roleChat,
    rerank: s.roleRerank,
  };
  const roles = outcome.roles ?? (outcome.detail ?? "").split(",").map((role) => role.trim()).filter(Boolean);
  return roles.map((role) => names[role] ?? s.roleOther).join(", ");
}

type RepairProps = {
  /** Set when the app started in safe mode after a problem. */
  isSafeMode?: boolean;
  /** The health splash opened Repair; `problem` is the runtime's own message, if any. */
  isStartupProblem?: boolean;
  problem?: string | null;
  /** `RuntimeStatus.message_kind` of `problem`. */
  problemKind?: string | null;
  /** Theme to show after Reset settings. */
  onThemeChange?: (theme: ThemeMode) => void;
};

/** The runtime's problem in the UI language: the UI's own sentence for known kinds; the core's English text only in the English UI. */
export function runtimeProblemText(
  problem: string | null,
  kind: string | null,
  s: ShellStrings,
  language: UiLanguage,
): string | null {
  // The copy catalogs carry every `RuntimeStatus.message_kind` with its next step (twin test).
  if (kind && kind !== "other") {
    const text = kindText(copyFor(language), "runtime", kind);
    if (text) {
      return text;
    }
  }
  const known: Record<string, ShellKey> = {
    low_memory: "rtLowMemory",
    crashed: "rtCrashed",
    blocked: "rtBlocked",
    missing_dll: "rtMissingDll",
    not_installed: "rtNotInstalled",
    exited: "rtExited",
    timeout: "rtTimeout",
    io: "rtIo",
    downloading: "rtDownloading",
    damaged: "rtDamaged",
  };
  const key = kind ? known[kind] : undefined;
  if (key) {
    return s[key];
  }
  return language === "en" ? problem : null;
}

export function Repair({
  isSafeMode = false,
  isStartupProblem = false,
  problem = null,
  problemKind = null,
  onThemeChange,
}: RepairProps) {
  const s = useShellStrings();
  const copy = useCopy();
  const language = useUiLanguage();
  const [running, setRunning] = useState<CommandName | OptionalCommandName | null>(null);
  const [outcome, setOutcomeState] = useState<Outcome | null>(null);
  // Which action the outcome belongs to: it is shown on that row, next to the button that ran it,
  // so it is seen at small heights, and it is announced (a Banner has no live region, UX3-04).
  const [outcomeFor, setOutcomeFor] = useState<string | null>(null);
  const announce = useAnnounce({ hasReplace: true });

  function setOutcome(next: Outcome | null, action: string | null = null) {
    setOutcomeState(next);
    setOutcomeFor(next ? action : null);
    if (next) {
      announce(next.text, next.ok ? "polite" : "assertive");
    }
  }
  const [confirming, setConfirming] = useState<RepairAction | null>(null);
  const [confirmingFile, setConfirmingFile] = useState<FileAction | null>(null);
  const [update] = useUpdateStatus();
  const previous = update?.previous_version ?? null;

  const fileLabel: Record<FileAction, string> = {
    repair_remove_models: copy.repRemoveModels,
    repair_move_data: copy.repMoveData,
    repair_reinstall_previous: copy.repReinstall,
  };
  const fileBody: Record<FileAction, string> = {
    repair_remove_models: copy.repRemoveModelsBody,
    repair_move_data: copy.repMoveDataBody,
    repair_reinstall_previous: previous
      ? fillCopy(copy.repReinstallBody, { version: previous })
      : copy.repReinstallBodyNone,
  };
  const fileConfirm: Record<FileAction, { title: string; body: string; action: string } | null> = {
    repair_remove_models: {
      title: copy.repConfirmRemoveModels,
      body: copy.repConfirmRemoveModelsBody,
      action: copy.repRemoveModels,
    },
    repair_move_data: {
      title: copy.repConfirmMoveData,
      body: copy.repConfirmMoveDataBody,
      action: copy.repMoveDataAction,
    },
    // Without a kept installer this only opens the releases page: nothing to confirm.
    repair_reinstall_previous: previous
      ? {
          title: copy.repConfirmReinstall,
          body: fillCopy(copy.repConfirmReinstallBody, { version: previous }),
          action: copy.repReinstallAction,
        }
      : null,
  };

  async function runFile(action: FileAction) {
    setRunning(action);
    setOutcome(null);
    try {
      const result = await invokeOptional<RepairOutcome>(action, action === "repair_move_data" ? { dir: null } : undefined);
      setOutcome(repairOutcomeText(action, result, copy, language), action);
    } catch (problem) {
      setOutcome({ ok: false, text: fill(s.repFailed, { action: fileLabel[action], reason: errorText(problem) }).trim() }, action);
    } finally {
      setRunning(null);
    }
  }

  /** After a reset the defaults are in the settings store; show them right away. */
  async function applyStoredSettings() {
    try {
      const settings = await invokeCommand<Record<string, unknown> | null>("settings_get");
      if (settings && isLanguage(settings.language)) {
        saveLanguage(settings.language);
      }
      if (settings && isThemeMode(settings.theme)) {
        saveTheme(settings.theme);
        onThemeChange?.(settings.theme);
      }
    } catch {
      // The screens keep what they show; the next start reads the defaults.
    }
  }

  async function run(action: RepairAction) {
    const name = s[action.label];
    setRunning(action.command);
    setOutcome(null);
    try {
      const result = await invokeCommand<unknown>(action.command);
      if (verifyResultHealthy(result)) {
        if (action.command === "repair_reset_settings") {
          await applyStoredSettings();
        }
        setOutcome({ ok: true, text: fill(s.repDone, { action: name }) }, action.command);
      } else {
        setOutcome({ ok: false, text: fill(s.repFailed, { action: name, reason: "" }).trim() }, action.command);
      }
    } catch (problem) {
      setOutcome({ ok: false, text: fill(s.repFailed, { action: name, reason: errorText(problem) }).trim() }, action.command);
    } finally {
      setRunning(null);
    }
  }

  /** The row's own text, plus the outcome of the action it ran (next to its button). */
  function rowDescription(body: string, action: string) {
    if (!outcome || outcomeFor !== action) {
      // An element, not a string: Astryx cuts a string description after one line.
      return <>{body}</>;
    }
    return (
      <VStack gap={1}>
        <Text as="span" color="secondary">
          {body}
        </Text>
        <Text as="span" weight="semibold" data-repair-outcome={outcome.ok ? "ok" : "error"}>
          {outcome.text}
        </Text>
      </VStack>
    );
  }

  return (
    <VStack gap={5}>
      <VStack gap={2}>
        <Heading level={1}>{s.repTitle}</Heading>
        <Text as="p" color="secondary">
          {s.repBody}
        </Text>
      </VStack>
      {isSafeMode ? <Banner status="warning" title={s.repSafeMode} /> : null}
      {isStartupProblem ? (
        <Banner
          status="warning"
          title={s.splashProblem}
          description={runtimeProblemText(problem, problemKind, s, language) ?? undefined}
        />
      ) : null}

      <Card padding={2}>
        <List hasDividers>
          {REPAIR_ACTIONS.map((action) => (
            <ListItem
              key={action.command}
              label={s[action.label]}
              description={rowDescription(s[action.body], action.command)}
              endContent={
                <Button
                  label={s.repRun}
                  aria-label={`${s.repRun}: ${s[action.label]}`}
                  variant="secondary"
                  isLoading={running === action.command}
                  isDisabled={running !== null && running !== action.command}
                  onClick={() => {
                    if (action.confirm) {
                      setConfirming(action);
                    } else {
                      void run(action);
                    }
                  }}
                />
              }
            />
          ))}
          {FILE_ACTIONS.map((action) => (
            <ListItem
              key={action}
              label={fileLabel[action]}
              description={rowDescription(fileBody[action], action)}
              endContent={
                <Button
                  label={s.repRun}
                  aria-label={`${s.repRun}: ${fileLabel[action]}`}
                  variant="secondary"
                  isLoading={running === action}
                  isDisabled={running !== null && running !== action}
                  onClick={() => {
                    if (fileConfirm[action]) {
                      setConfirmingFile(action);
                    } else {
                      void runFile(action);
                    }
                  }}
                />
              }
            />
          ))}
        </List>
      </Card>
      <AlertDialog
        isOpen={confirmingFile !== null}
        onOpenChange={(open) => {
          if (!open) {
            setConfirmingFile(null);
          }
        }}
        title={confirmingFile ? (fileConfirm[confirmingFile]?.title ?? "") : ""}
        description={confirmingFile ? (fileConfirm[confirmingFile]?.body ?? "") : ""}
        cancelLabel={s.cancel}
        actionLabel={confirmingFile ? (fileConfirm[confirmingFile]?.action ?? s.repRun) : s.repRun}
        actionVariant={confirmingFile === "repair_move_data" ? "primary" : "destructive"}
        onAction={() => {
          const action = confirmingFile;
          setConfirmingFile(null);
          if (action) {
            void runFile(action);
          }
        }}
      />
      <AlertDialog
        isOpen={confirming !== null}
        onOpenChange={(open) => {
          if (!open) {
            setConfirming(null);
          }
        }}
        title={confirming?.confirm ? s[confirming.confirm.title] : ""}
        description={confirming?.confirm ? s[confirming.confirm.body] : ""}
        cancelLabel={s.cancel}
        actionLabel={confirming?.confirm ? s[confirming.confirm.action] : s.repRun}
        actionVariant="destructive"
        onAction={() => {
          const action = confirming;
          setConfirming(null);
          if (action) {
            void run(action);
          }
        }}
      />
    </VStack>
  );
}
