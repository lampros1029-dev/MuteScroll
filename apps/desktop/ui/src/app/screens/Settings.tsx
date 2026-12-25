/**
 * Settings (ULTRAPLAN 6.8): General, Answers, Storage, Network, Privacy, Help
 * and repair, About, and the Advanced toggle that holds model selection.
 * Values go to `settings_set` (lane L5: theme, language, model, advanced,
 * proxy_mode, proxy_url, models_dir), which validates and stores them in
 * `catalog.sqlite` on this PC.
 */
import { useEffect, useState, type ReactNode } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { Kbd } from "@astryxdesign/core/Kbd";
import { Selector } from "@astryxdesign/core/Selector";
import { List, ListItem } from "@astryxdesign/core/List";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Stack";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { fill as fillCopy, useCopy, type Copy } from "../../copy";
import { toSettingsView, type SettingsView } from "../../ipc/adapters";
import { inTauri, invokeCommand } from "../../ipc/client";
import { notifySettingsChanged, SafeModeBanner } from "../SafeModeBanner";
import { modelsFolder } from "../shell/components-model";
import { useComponents } from "../shell/components-store";
import { toHardwareProbe, type HardwareProbe } from "../shell/hardware";
import { fill, useShellStrings, type ShellKey } from "../shell/strings";
import {
  isThemeMode,
  saveLanguage,
  saveTheme,
  storedTheme,
  useUiLanguage,
  type ThemeMode,
} from "../theme";
import { UpdateSection } from "../Updates";
import { Advanced } from "./Advanced";

const ADVANCED_KEY = "ms_desktop_advanced";
const PROXY_KEY = "ms_desktop_proxy";

function readFlag(key: string, fallback: boolean): boolean {
  try {
    const value = window.localStorage.getItem(key);
    return value === null ? fallback : value === "1";
  } catch {
    return fallback;
  }
}

function writeValue(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // The preview keeps the in-memory value.
  }
}

function readValue(key: string): string {
  try {
    return window.localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

/**
 * Empty (use the Windows proxy), or what `settings_set` accepts for
 * `proxy_url`: http, https or socks5, a host, no user name or password, no path.
 */
export function validProxy(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) {
    return true;
  }
  try {
    const url = new URL(trimmed);
    return (
      ["http:", "https:", "socks5:", "socks5h:"].includes(url.protocol) &&
      Boolean(url.hostname) &&
      !url.username &&
      !url.password &&
      (url.pathname === "" || url.pathname === "/") &&
      !url.search &&
      !url.hash
    );
  } catch {
    return false;
  }
}

/** The `settings_set` fields for the proxy box. */
export function proxyPatch(value: string): { proxy_mode: "system" | "manual"; proxy_url: string } {
  const trimmed = value.trim();
  return trimmed ? { proxy_mode: "manual", proxy_url: trimmed } : { proxy_mode: "system", proxy_url: "" };
}

const MB = 1024 * 1024;

/** Download speed caps (ULTRAPLAN 6.6: Off / 1 / 2 / 5 / 10 MB/s; the low steps fit slow lines). */
export const DOWNLOAD_LIMITS_MB = [1, 2, 5, 10] as const;

/** Selector options for the cap; a stored value that is not a step keeps its own option. */
export function downloadLimitOptions(current: number | null, copy: Copy): Array<{ value: string; label: string }> {
  const steps = DOWNLOAD_LIMITS_MB.map((mb) => mb * MB);
  const values = current && !steps.includes(current) ? [...steps, current].sort((a, b) => a - b) : steps;
  return [
    { value: "0", label: copy.setDownloadLimitOff },
    ...values.map((bps) => ({
      value: String(bps),
      label: fillCopy(copy.setDownloadLimitMbps, { n: Number((bps / MB).toFixed(1)) }),
    })),
  ];
}

/** The `settings_set` field for a Selector value: 0 means no limit. */
export function downloadLimitPatch(value: string): { download_limit_bps: number } {
  const bps = Number(value);
  return { download_limit_bps: Number.isFinite(bps) && bps > 0 ? Math.floor(bps) : 0 };
}

async function appVersion(): Promise<string | null> {
  if (!inTauri()) {
    return null;
  }
  try {
    const { getVersion } = await import("@tauri-apps/api/app");
    return await getVersion();
  } catch {
    return null;
  }
}

type SettingsProps = {
  onThemeChange?: (theme: ThemeMode) => void;
  onRepair?: () => void;
  onHelp?: () => void;
  onComponents?: () => void;
};

export type SettingsSection =
  | "general"
  | "updates"
  | "answers"
  | "storage"
  | "network"
  | "privacy"
  | "help"
  | "advanced"
  | "about";

/** The settings-sidebar sections (ULTRAPLAN 6.8), in order. */
export const SECTIONS: readonly SettingsSection[] = [
  "general",
  "updates",
  "answers",
  "storage",
  "network",
  "privacy",
  "help",
  "advanced",
  "about",
];

const SECTION_LABEL: Record<Exclude<SettingsSection, "updates">, ShellKey> = {
  general: "setGeneral",
  answers: "setAnswers",
  storage: "setStorage",
  network: "setNetwork",
  privacy: "setPrivacy",
  help: "setHelpRepair",
  advanced: "setAdvanced",
  about: "setAbout",
};

const SECTION_KEY = "ms_desktop_settings_section";

export function isSettingsSection(value: unknown): value is SettingsSection {
  return typeof value === "string" && (SECTIONS as readonly string[]).includes(value);
}

function readSection(): SettingsSection {
  try {
    const value = window.sessionStorage.getItem(SECTION_KEY);
    return isSettingsSection(value) ? value : "general";
  } catch {
    return "general";
  }
}

const SHORTCUTS: Array<{ keys: string; label: "scPalette" | "scAsk" | "scAdd" | "scSettings" | "scHelp" }> = [
  { keys: "Ctrl+K", label: "scPalette" },
  { keys: "Ctrl+N", label: "scAsk" },
  { keys: "Ctrl+O", label: "scAdd" },
  { keys: "Ctrl+,", label: "scSettings" },
  { keys: "F1", label: "scHelp" },
];

export function Settings({ onThemeChange, onRepair, onHelp, onComponents }: SettingsProps) {
  const s = useShellStrings();
  const copy = useCopy();
  const [view, setView] = useState<SettingsView | null>(null);
  const [networkNote, setNetworkNote] = useState<string | null>(null);
  const language = useUiLanguage();
  const { rows, summary } = useComponents();
  const [theme, setTheme] = useState<ThemeMode>(storedTheme);
  const [advanced, setAdvanced] = useState(() => readFlag(ADVANCED_KEY, false));
  const [proxy, setProxy] = useState(() => readValue(PROXY_KEY));
  const [proxyState, setProxyState] = useState<"idle" | "saved" | "invalid">("idle");
  const [modelsDir, setModelsDir] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [probe, setProbe] = useState<HardwareProbe | null>(null);
  const [version, setVersion] = useState<string | null>(null);
  const [section, setSection] = useState<SettingsSection>(readSection);

  function chooseSection(next: SettingsSection) {
    setSection(next);
    try {
      window.sessionStorage.setItem(SECTION_KEY, next);
    } catch {
      // The preview keeps the in-memory section.
    }
  }

  useEffect(() => {
    let cancelled = false;
    void invokeCommand<Record<string, unknown> | null>("settings_get")
      .then((settings) => {
        if (cancelled || !settings) {
          return;
        }
        setView(toSettingsView(settings));
        if (isThemeMode(settings.theme)) {
          setTheme(settings.theme);
        }
        if (typeof settings.advanced === "boolean") {
          setAdvanced(settings.advanced);
        }
        if (typeof settings.proxy_url === "string") {
          setProxy(settings.proxy_url);
        } else if (settings.proxy_mode === "system") {
          setProxy("");
        }
        if (typeof settings.models_dir === "string" && settings.models_dir) {
          setModelsDir(settings.models_dir);
        }
      })
      .catch(() => undefined);
    void invokeCommand<unknown>("system_probe")
      .then((raw) => {
        if (!cancelled) {
          setProbe(toHardwareProbe(raw));
        }
      })
      .catch(() => undefined);
    void appVersion().then((value) => {
      if (!cancelled) {
        setVersion(value);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  function saveProxy() {
    if (!validProxy(proxy)) {
      setProxyState("invalid");
      return;
    }
    const value = proxy.trim();
    void invokeCommand<Record<string, unknown> | null>("settings_set", proxyPatch(value))
      .then((settings) => {
        writeValue(PROXY_KEY, value);
        setProxy(typeof settings?.proxy_url === "string" ? settings.proxy_url : value);
        setProxyState("saved");
      })
      .catch((error: unknown) => {
        setProxyState("invalid");
        setProblem(typeof error === "string" ? error : null);
      });
  }

  /** Saves one network field; the core's answer is what the screen shows next. */
  function saveNetwork(patch: Record<string, unknown>) {
    setNetworkNote(null);
    void invokeCommand<Record<string, unknown> | null>("settings_set", patch)
      .then((settings) => {
        const next = toSettingsView(settings);
        setView((current) => ({
          ...(current ?? next),
          downloadLimitBps: next.downloadLimitBps !== undefined ? next.downloadLimitBps : current?.downloadLimitBps,
          offline: next.offline !== undefined ? next.offline : current?.offline,
          askOnMetered: next.askOnMetered !== undefined ? next.askOnMetered : current?.askOnMetered,
          embedOnBattery: next.embedOnBattery !== undefined ? next.embedOnBattery : current?.embedOnBattery,
        }));
        setNetworkNote(copy.setSavedHere);
        notifySettingsChanged();
      })
      .catch((error: unknown) => {
        // The core says why (in the app's language); the screen shows what is stored again.
        setNetworkNote(typeof error === "string" && error ? error : copy.setSaveFailed);
        void invokeCommand<unknown>("settings_get")
          .then((settings) => setView(toSettingsView(settings)))
          .catch(() => undefined);
      });
  }

  const chatRow = rows.find((row) => row.role === "chat" && row.status === "ready") ?? null;
  const device = !summary.chatReady
    ? s.setDeviceUnknown
    : probe?.chatDevice === "gpu"
      ? s.setDeviceGpu
      : s.setDeviceCpu;
  const folder = modelsDir ?? modelsFolder(rows);

  const general = (
    <VStack gap={4}>
      <Heading level={2}>{s.setGeneral}</Heading>
      <VStack gap={2}>
        <Text weight="semibold">{s.setLanguage}</Text>
        <SegmentedControl
          label={s.setLanguage}
          value={language}
          onChange={(value) => {
            if (value === "en" || value === "el") {
              saveLanguage(value);
              void invokeCommand("settings_set", { language: value }).catch(() => undefined);
            }
          }}
        >
          <SegmentedControlItem value="en" label="English" />
          <SegmentedControlItem value="el" label="Ελληνικά" />
        </SegmentedControl>
      </VStack>
      <VStack gap={2}>
        <Text weight="semibold">{s.setTheme}</Text>
        <SegmentedControl
          label={s.setTheme}
          value={theme}
          onChange={(value) => {
            if (!isThemeMode(value)) {
              return;
            }
            setTheme(value);
            saveTheme(value);
            onThemeChange?.(value);
            void invokeCommand("settings_set", { theme: value }).catch(() => undefined);
          }}
        >
          <SegmentedControlItem value="system" label={s.themeSystem} />
          <SegmentedControlItem value="light" label={s.themeLight} />
          <SegmentedControlItem value="dark" label={s.themeDark} />
        </SegmentedControl>
      </VStack>
      <MetadataList title={s.setShortcuts} columns={1}>
        {SHORTCUTS.map((shortcut) => (
          <MetadataListItem key={shortcut.keys} label={s[shortcut.label]}>
            <Kbd keys={shortcut.keys} />
          </MetadataListItem>
        ))}
      </MetadataList>
    </VStack>
  );

  const answers = (
    <VStack gap={3}>
      <Heading level={2}>{s.setAnswers}</Heading>
      <Text as="p">{device}</Text>
      {chatRow?.modelName ? (
        <Text color="secondary">{fill(s.setAnswerModel, { name: chatRow.modelName })}</Text>
      ) : null}
      <Text as="p" color="secondary">
        {s.setAnswersAdvancedHint}
      </Text>
      {view && view.embedOnBattery !== undefined ? (
        <Switch
          label={copy.setEmbedOnBattery}
          description={copy.setEmbedOnBatteryBody}
          value={view.embedOnBattery}
          onChange={(checked) => {
            setView((current) => (current ? { ...current, embedOnBattery: checked } : current));
            saveNetwork({ embed_on_battery: checked });
          }}
        />
      ) : null}
    </VStack>
  );

  const storage = (
    <VStack gap={3}>
      <Heading level={2}>{s.setStorage}</Heading>
      {folder ? (
        <MetadataList columns={1}>
          <MetadataListItem label={s.setComponentsFolder}>
            <Text wordBreak="break-all">{folder}</Text>
          </MetadataListItem>
        </MetadataList>
      ) : null}
      <Text color="secondary">{s.setBackupHint}</Text>
      {onComponents ? (
        <HStack>
          <Button label={s.setManage} variant="secondary" onClick={onComponents} />
        </HStack>
      ) : null}
    </VStack>
  );

  const network = (
    <VStack gap={3}>
      <Heading level={2}>{s.setNetwork}</Heading>
      <TextInput
        label={s.setProxy}
        description={s.setProxyHint}
        value={proxy}
        width="100%"
        autoComplete="off"
        hasSpellCheck={false}
        status={
          proxyState === "invalid"
            ? { type: "error", message: problem ?? s.setProxyInvalid }
            : proxyState === "saved"
              ? { type: "success", message: s.setProxySaved }
              : undefined
        }
        onChange={(value) => {
          setProxy(value);
          setProxyState("idle");
          setProblem(null);
        }}
        onEnter={saveProxy}
      />
      <HStack>
        <Button label={s.setProxySave} variant="secondary" onClick={saveProxy} />
      </HStack>
      {view && view.downloadLimitBps !== undefined ? (
        <Selector
          label={copy.setDownloadLimit}
          description={copy.setDownloadLimitHint}
          options={downloadLimitOptions(view.downloadLimitBps, copy)}
          value={String(view.downloadLimitBps ?? 0)}
          onChange={(value) => {
            if (typeof value === "string") {
              const patch = downloadLimitPatch(value);
              setView((current) => (current ? { ...current, downloadLimitBps: patch.download_limit_bps || null } : current));
              saveNetwork(patch);
            }
          }}
        />
      ) : null}
      {view && view.askOnMetered !== undefined ? (
        <Switch
          label={copy.setAskOnMetered}
          description={copy.setAskOnMeteredBody}
          value={view.askOnMetered}
          onChange={(checked) => {
            setView((current) => (current ? { ...current, askOnMetered: checked } : current));
            saveNetwork({ ask_on_metered: checked });
          }}
        />
      ) : null}
      {view && view.offline !== undefined ? (
        <Switch
          label={copy.setOffline}
          description={copy.setOfflineBody}
          value={view.offline}
          onChange={(checked) => {
            setView((current) => (current ? { ...current, offline: checked } : current));
            saveNetwork({ offline: checked });
          }}
        />
      ) : null}
      {networkNote ? (
        <Text as="p" color="secondary" role="status">
          {networkNote}
        </Text>
      ) : null}
    </VStack>
  );

  const privacy = (
    <VStack gap={3}>
      <Heading level={2}>{s.setPrivacy}</Heading>
      <Text as="p">{s.setPrivacyBody}</Text>
      <HStack>
        <Button
          label={s.setOpenLogs}
          variant="secondary"
          onClick={() => {
            void invokeCommand("open_external", { url: null, folder: "logs" }).catch(() => undefined);
          }}
        />
      </HStack>
    </VStack>
  );

  const help = (
    <VStack gap={3}>
      <Heading level={2}>{s.setHelpRepair}</Heading>
      <HStack gap={3} wrap="wrap">
        {onHelp ? <Button label={s.setOpenHelp} variant="secondary" onClick={onHelp} /> : null}
        {onRepair ? <Button label={s.setOpenRepair} variant="secondary" onClick={onRepair} /> : null}
      </HStack>
    </VStack>
  );

  const advancedSection = (
    <VStack gap={3}>
      <Heading level={2}>{s.setAdvanced}</Heading>
      <Switch
        label={s.setAdvancedToggle}
        description={s.setAdvancedBody}
        value={advanced}
        onChange={(checked) => {
          setAdvanced(checked);
          writeValue(ADVANCED_KEY, checked ? "1" : "0");
          void invokeCommand("settings_set", { advanced: checked }).catch(() => undefined);
        }}
      />
      {advanced ? <Advanced headingLevel={3} isEmbedded /> : null}
    </VStack>
  );

  const about = (
    <VStack gap={2}>
      <Heading level={2}>{s.setAbout}</Heading>
      <Text>{version ? `${s.product} ${version}` : s.product}</Text>
      <Text color="secondary">{s.licenseShort}</Text>
      <Text color="secondary">{s.promise}</Text>
    </VStack>
  );

  const panels: Record<SettingsSection, ReactNode> = {
    general,
    updates: <UpdateSection />,
    answers,
    storage,
    network,
    privacy,
    help,
    advanced: advancedSection,
    about,
  };

  return (
    <VStack gap={5}>
      <VStack gap={2}>
        <Heading level={1}>{s.setTitle}</Heading>
        <Text as="p" color="secondary">
          {s.setBody}
        </Text>
      </VStack>
      <SafeModeBanner view={view} onRepair={onRepair} />
      <HStack gap={6} vAlign="start">
        <VStack width={208}>
          <List aria-label={s.setSections} density="compact">
            {SECTIONS.map((id) => (
              <ListItem
                key={id}
                label={id === "updates" ? copy.updTitle : s[SECTION_LABEL[id]]}
                isSelected={section === id}
                aria-current={section === id ? "page" : undefined}
                onClick={() => chooseSection(id)}
              />
            ))}
          </List>
        </VStack>
        <StackItem size="fill">
          <Card padding={5} width="100%">
            {panels[section]}
          </Card>
        </StackItem>
      </HStack>
    </VStack>
  );
}
