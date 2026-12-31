/**
 * Updates (ULTRAPLAN 6.2 "Update", 6.8 General, 7.5): the banner when a downloaded update is
 * ready (or the running version is blocked), and the Settings section with the switch, the
 * version on this PC, the last check, "Check now" and "Install now". The core decides when a
 * check may run (Offline mode, safe mode, unsigned builds) and when an install may start
 * (never during an answer, an import or a download).
 */
import { useEffect, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { fill, localeOf, useCopy, useLanguage, type Copy, type Language } from "../copy";
import { kindText } from "../copy/kinds";
import { EVENTS, type UpdateStatus } from "../ipc/bindings";
import { invokeCommand, invokeOptional, listenEvent, openExternal, type Unlisten } from "../ipc/client";
import { notifySettingsChanged } from "./SafeModeBanner";

/** Reads `update_status` and follows `app://update`. Null until the core answers. */
export function useUpdateStatus(): [UpdateStatus | null, (next: UpdateStatus) => void] {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  useEffect(() => {
    let mounted = true;
    let stop: Unlisten | null = null;
    void invokeOptional<UpdateStatus>("update_status")
      .then((next) => {
        if (mounted && next) {
          setStatus(next);
        }
      })
      .catch(() => undefined);
    void listenEvent<UpdateStatus>(EVENTS.appUpdate, (next) => {
      if (mounted && next && typeof next === "object") {
        setStatus(next);
      }
    }).then((unlisten) => {
      if (mounted) {
        stop = unlisten;
      } else {
        unlisten();
      }
    });
    return () => {
      mounted = false;
      stop?.();
    };
  }, []);
  return [status, setStatus];
}

/** The one-line state the Settings section shows: why checks are off, or what they found. */
export function updateLine(status: UpdateStatus, copy: Copy): string {
  if (status.off_reason) {
    return kindText(copy, "updateOff", status.off_reason) ?? copy.k_updateState_idle;
  }
  if (status.state === "error" && status.error_kind) {
    return kindText(copy, "updateError", status.error_kind) ?? copy.k_updateState_error;
  }
  return kindText(copy, "updateState", status.state, { version: status.version ?? "" }) ?? copy.k_updateState_idle;
}

/** "Install now" refused: the reason (it waits for an answer, an import or a download). */
export function installRefusal(status: UpdateStatus, copy: Copy): string | null {
  const kind = status.error_kind ?? status.waits_for;
  return kind ? kindText(copy, "updateError", kind) : null;
}

/** Whether the banner shows: a ready update, or a blocked running version. */
export function bannerKind(status: UpdateStatus | null): "blocked" | "ready" | null {
  if (!status) {
    return null;
  }
  if (status.blocked) {
    return "blocked";
  }
  return status.state === "ready" && status.version ? "ready" : null;
}

/** The app's releases page (the same page Repair opens). */
export const RELEASES_URL = "https://github.com/lampros1029-dev/MuteScroll/releases";

/**
 * What a blocked version's banner offers (UX3-03): Install now only once the fixed version is
 * downloaded; while it downloads, its progress; when checks may run, Check now; when they are
 * off (Offline mode, safe mode, a build without the signing key), the releases page.
 */
export type BlockedStep = "install" | "wait" | "check" | "releases";

export function blockedStep(status: UpdateStatus): BlockedStep {
  if (status.state === "ready") {
    return "install";
  }
  if (status.state === "downloading" || status.state === "checking" || status.state === "installing") {
    return "wait";
  }
  if (!status.off_reason || status.off_reason === "switched_off") {
    return "check";
  }
  return "releases";
}

export function blockedBody(status: UpdateStatus, copy: Copy): string {
  switch (blockedStep(status)) {
    case "install":
      return copy.updBannerBlockedBody;
    case "wait":
      return kindText(copy, "updateState", status.state, { version: status.version ?? "" }) ?? copy.updBannerBlockedCheck;
    case "check":
      return copy.updBannerBlockedCheck;
    default:
      return copy.updBannerBlockedReleases;
  }
}

async function installNow(setStatus: (next: UpdateStatus) => void, setNote: (note: string | null) => void, copy: Copy) {
  setNote(null);
  try {
    const next = await invokeOptional<UpdateStatus>("update_install");
    if (next) {
      setStatus(next);
      setNote(installRefusal(next, copy));
    }
  } catch {
    setNote(copy.k_updateError_other);
  }
}

type UpdateBannerProps = {
  status: UpdateStatus | null;
  setStatus: (next: UpdateStatus) => void;
  /** "Later": the ready banner hides until the next start (a blocked version always shows). */
  onLater: () => void;
};

/** Shown above every screen while an update is ready or this version is blocked. */
export function UpdateBanner({ status, setStatus, onLater }: UpdateBannerProps) {
  const copy = useCopy();
  const [note, setNote] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const kind = bannerKind(status);
  if (!status || !kind) {
    return null;
  }
  const step = kind === "blocked" ? blockedStep(status) : "install";
  const canInstall = status.state === "ready";
  async function checkNow() {
    setChecking(true);
    setNote(null);
    try {
      const next = await invokeOptional<UpdateStatus>("update_check");
      if (next) {
        setStatus(next);
      }
    } catch {
      setNote(copy.k_updateState_error);
    } finally {
      setChecking(false);
    }
  }
  const actions = (
    <HStack gap={2}>
      {canInstall ? (
        <Button label={copy.updInstallNow} variant="primary" onClick={() => void installNow(setStatus, setNote, copy)} />
      ) : null}
      {step === "check" ? (
        <Button label={copy.updCheckNow} variant="primary" isLoading={checking} onClick={() => void checkNow()} />
      ) : null}
      {step === "releases" ? (
        <Button label={copy.updOpenReleases} variant="primary" onClick={() => void openExternal(RELEASES_URL)} />
      ) : null}
      {status.notes_url ? (
        <Button label={copy.updNotes} variant="secondary" onClick={() => void openExternal(status.notes_url ?? "")} />
      ) : null}
    </HStack>
  );
  return (
    <Banner
      status={kind === "blocked" ? "warning" : "info"}
      title={kind === "blocked" ? copy.updBannerBlocked : fill(copy.updBannerReady, { version: status.version ?? "" })}
      description={note ?? (kind === "blocked" ? blockedBody(status, copy) : copy.updBannerReadyBody)}
      endContent={actions}
      isDismissable={kind === "ready"}
      onDismiss={onLater}
      dismissLabel={copy.updLater}
    />
  );
}

function formatWhen(ms: number | null, language: Language, never: string): string {
  if (!ms) {
    return never;
  }
  return new Intl.DateTimeFormat(localeOf(language), { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
}

/** Settings → Updates. */
export function UpdateSection() {
  const copy = useCopy();
  const language = useLanguage();
  const [status, setStatus] = useUpdateStatus();
  const [checking, setChecking] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  async function checkNow() {
    setChecking(true);
    setNote(null);
    try {
      const next = await invokeOptional<UpdateStatus>("update_check");
      if (next) {
        setStatus(next);
      }
    } catch {
      setNote(copy.k_updateState_error);
    } finally {
      setChecking(false);
    }
  }

  const switchedOn = status?.enabled ?? true;
  const offReason = status?.off_reason ?? null;
  const canCheck = offReason === null || offReason === "switched_off";

  return (
    <VStack gap={4}>
      <Heading level={2}>{copy.updTitle}</Heading>
      <Switch
        label={copy.updAuto}
        description={copy.updAutoBody}
        value={switchedOn}
        onChange={(checked) => {
          if (status) {
            setStatus({ ...status, enabled: checked, off_reason: checked ? null : (status.off_reason ?? "switched_off") });
          }
          void invokeCommand("settings_set", { update_checks: checked })
            .then(() => {
              notifySettingsChanged();
              return invokeOptional<UpdateStatus>("update_status");
            })
            .then((next) => {
              if (next) {
                setStatus(next);
              }
            })
            .catch(() => setNote(copy.setSaveFailed));
        }}
      />
      {status ? (
        <MetadataList columns={1}>
          <MetadataListItem label={copy.updCurrent}>
            <Text hasTabularNumbers>{status.current_version}</Text>
          </MetadataListItem>
          <MetadataListItem label={copy.updLastCheck}>
            <Text hasTabularNumbers>{formatWhen(status.last_check_at, language, copy.updNever)}</Text>
          </MetadataListItem>
          {status.version ? (
            <MetadataListItem label={copy.updAvailable}>
              <Text hasTabularNumbers>{status.version}</Text>
            </MetadataListItem>
          ) : null}
        </MetadataList>
      ) : null}
      {status ? (
        <Text as="p" color="secondary" role="status">
          {note ?? updateLine(status, copy)}
        </Text>
      ) : null}
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.updCheckNow}
          variant="secondary"
          isLoading={checking || status?.state === "checking"}
          isDisabled={!canCheck}
          onClick={() => void checkNow()}
        />
        {status?.state === "ready" ? (
          <Button label={copy.updInstallNow} variant="primary" onClick={() => void installNow(setStatus, setNote, copy)} />
        ) : null}
      </HStack>
    </VStack>
  );
}
