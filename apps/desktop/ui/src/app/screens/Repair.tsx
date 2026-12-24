/**
 * Repair / Safe mode (ULTRAPLAN 6.2, 7.7). Every action runs on this PC.
 * Destructive ones (reset, restore) ask first.
 */
import { useState } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { List, ListItem } from "@astryxdesign/core/List";
import { VStack } from "@astryxdesign/core/Stack";
import { Heading, Text } from "@astryxdesign/core/Text";
import type { CommandName } from "../../ipc/bindings";
import { errorText, invokeCommand } from "../../ipc/client";
import { fill, useShellStrings, type ShellKey, type ShellStrings } from "../shell/strings";
import { isThemeMode, saveLanguage, saveTheme, useUiLanguage, type ThemeMode } from "../theme";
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
  language: string,
): string | null {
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
  const language = useUiLanguage();
  const [running, setRunning] = useState<CommandName | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [confirming, setConfirming] = useState<RepairAction | null>(null);

  /** After a reset the defaults are in the settings store; show them right away. */
  async function applyStoredSettings() {
    try {
      const settings = await invokeCommand<Record<string, unknown> | null>("settings_get");
      if (settings && (settings.language === "en" || settings.language === "el")) {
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
        setOutcome({ ok: true, text: fill(s.repDone, { action: name }) });
      } else {
        setOutcome({ ok: false, text: fill(s.repFailed, { action: name, reason: "" }).trim() });
      }
    } catch (problem) {
      setOutcome({ ok: false, text: fill(s.repFailed, { action: name, reason: errorText(problem) }).trim() });
    } finally {
      setRunning(null);
    }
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
      {outcome ? (
        <Banner
          status={outcome.ok ? "success" : "error"}
          title={outcome.text}
          isDismissable
          onDismiss={() => setOutcome(null)}
          dismissLabel={s.close}
        />
      ) : null}
      <Card padding={2}>
        <List hasDividers>
          {REPAIR_ACTIONS.map((action) => (
            <ListItem
              key={action.command}
              label={s[action.label]}
              description={s[action.body]}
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
        </List>
      </Card>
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
