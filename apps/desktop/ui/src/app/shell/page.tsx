import { useCallback, useEffect, useRef, useState } from "react";
import { AppShell } from "@astryxdesign/core/AppShell";
import { Button } from "@astryxdesign/core/Button";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import {
  SideNav,
  SideNavHeading,
  SideNavItem,
  SideNavSection,
} from "@astryxdesign/core/SideNav";
import { HStack, StackItem } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Text } from "@astryxdesign/core/Text";
import { EVENTS } from "../../ipc/bindings";
import { invokeOptional, listenEvent, type Unlisten } from "../../ipc/client";
import type { ThemeMode } from "../theme";
import { useLibrary } from "../library";
import { AppNotices } from "../AppNotices";
import { AssistantPrompt } from "../AssistantPrompt";
import { useSettingsView } from "../SafeModeBanner";
import { CommandPaletteHost } from "../CommandPaletteHost";
import { AddTranscripts } from "../screens/AddTranscripts";
import { Ask } from "../screens/Ask";
import { Chatbot } from "../screens/Chatbot";
import { Components } from "../screens/Components";
import { Connect } from "../screens/Connect";
import { Help } from "../screens/Help";
import { Home } from "../screens/Home";
import { Libraries } from "../screens/Libraries";
import { Reader } from "../screens/Reader";
import { Repair } from "../screens/Repair";
import { Search } from "../screens/Search";
import { Settings } from "../screens/Settings";
import { answersStatus, downloadMeter } from "./components-model";
import { useComponents } from "./components-store";
import {
  AddIcon,
  AskIcon,
  ConnectIcon,
  DownloadIcon,
  HelpIcon,
  HomeIcon,
  LibraryIcon,
  MuteScrollMark,
  ProfileIcon,
  SearchIcon,
  SettingsIcon,
} from "./icons";
import {
  contentWidthFor,
  isScreen,
  readerRequested,
  requestedScreen,
  shortcutTarget,
  type Screen,
} from "./navigation";
import { fill, useShellStrings } from "./strings";

export type { Screen } from "./navigation";

type ShellProps = {
  initialScreen?: Screen;
  /** Set when the health splash found a problem and opened Repair. */
  startupProblem?: string | null;
  /** `RuntimeStatus.message_kind` of that problem. */
  startupProblemKind?: string | null;
  /** The core started in safe mode after a problem; Repair shows the safe-mode banner. */
  safeMode?: boolean;
  onThemeChange?: (theme: ThemeMode) => void;
};

/** Status footer: search, answers, the download mini-meter and import progress (6.2). */
function StatusFooter({ onComponents }: { onComponents: () => void }) {
  const s = useShellStrings();
  const { rows, summary } = useComponents();
  const { importProgress } = useLibrary();
  const settings = useSettingsView();
  const answers = answersStatus(rows, summary, s, settings?.offline === true);
  const meter = downloadMeter(rows, summary, s);
  return (
    <LayoutFooter>
      <HStack gap={5} vAlign="center" role="status" aria-label={s.statusFooter}>
        <HStack gap={2} vAlign="center">
          <StatusDot variant="success" label={s.statusSearch} />
          <Text type="supporting" color="secondary" maxLines={1}>
            {s.statusSearch}
          </Text>
        </HStack>
        {answers ? (
          <HStack gap={2} vAlign="center">
            <StatusDot variant={answers.variant} label={answers.label} />
            <Text type="supporting" color="secondary" maxLines={1}>
              {answers.label}
            </Text>
          </HStack>
        ) : null}
        {importProgress ? (
          <Text type="supporting" color="secondary" maxLines={1} hasTabularNumbers>
            {fill(s.statusImporting, { done: importProgress.done, total: importProgress.total })}
          </Text>
        ) : null}
        <StackItem size="fill" />
        {meter ? (
          <Button
            label={meter}
            variant="ghost"
            size="sm"
            icon={<DownloadIcon width={16} height={16} />}
            onClick={onComponents}
          />
        ) : null}
      </HStack>
    </LayoutFooter>
  );
}

/** The last `app://navigate` request the shell showed (module scope, so a remount does not repeat it). */
let shownOpenRequest = 0;

/**
 * `app_take_screen` answers once per start, so the page asks once and shares the answer: a
 * remount (or React's development double effect) reuses it, and the mount that shows it clears it.
 */
let screenTaken: Promise<Screen | null> | null = null;
function takeRequestedScreen(): Promise<Screen | null> {
  screenTaken ??= invokeOptional<unknown>("app_take_screen").then(requestedScreen, () => null);
  return screenTaken;
}

export function ShellSideNav({
  initialScreen = "home",
  startupProblem = null,
  startupProblemKind = null,
  safeMode = false,
  onThemeChange,
}: ShellProps) {
  const s = useShellStrings();
  const [screen, setScreen] = useState<Screen>(initialScreen);
  const [paletteOpen, setPaletteOpen] = useState(false);
  /** Library that Search or Ask opens on, from the Libraries actions; null = every library. */
  const [scopeLibrary, setScopeLibrary] = useState<string | null>(null);
  /** Text Search opens with ("Search instead" on a refused answer). */
  const [searchText, setSearchText] = useState<string>("");
  const { selected, openAt, openTranscript, clearTranscript, openRequest } = useLibrary();

  // `mutescroll-desktop://open?transcript=…&t=…` (lane L5's `app://navigate`): the library
  // already points at that line; the shell shows the Reader.
  useEffect(() => {
    if (readerRequested(openRequest, shownOpenRequest)) {
      shownOpenRequest = openRequest;
      setScreen("reader");
    }
  }, [openRequest]);

  const go = useCallback(
    (next: Screen) => {
      clearTranscript();
      setScopeLibrary(null);
      setSearchText("");
      setScreen(next);
    },
    [clearTranscript],
  );

  /** "Search this library" / "Chat with this library". */
  const goScoped = useCallback(
    (next: "search" | "ask", libraryId: string | null) => {
      go(next);
      setScopeLibrary(libraryId);
    },
    [go],
  );

  function openReader(id: string, timestamp?: string) {
    openTranscript(id, timestamp);
    setScreen("reader");
  }

  // Opened from "«X» asked to search your libraries" (lane L5): show Connect, where the
  // question is answered. A page that starts reads it once; a running page gets the event.
  // `go` changes identity as the library loads, so the effect runs once and calls the latest.
  const goRef = useRef(go);
  goRef.current = go;
  useEffect(() => {
    let mounted = true;
    let stop: Unlisten | null = null;
    void listenEvent<unknown>(EVENTS.appScreen, (payload) => {
      const next = requestedScreen(payload);
      if (next) {
        goRef.current(next);
      }
    }).then((unlisten) => {
      if (mounted) {
        stop = unlisten;
      } else {
        unlisten();
      }
    });
    void takeRequestedScreen().then((next) => {
      if (mounted && next) {
        screenTaken = Promise.resolve(null);
        goRef.current(next);
      }
    });
    return () => {
      mounted = false;
      stop?.();
    };
  }, []);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      const target = shortcutTarget(event);
      if (target) {
        event.preventDefault();
        go(target);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go]);

  const item = (id: Screen, label: string, icon: typeof HomeIcon, selected = screen === id) => (
    <SideNavItem
      label={label}
      icon={icon}
      isSelected={selected}
      aria-current={selected ? "page" : undefined}
      onClick={() => go(id)}
    />
  );

  return (
    <AppShell
      contentPadding={0}
      sideNav={
        <SideNav
          collapsible
          resizable={{ defaultWidth: 248, minWidth: 216, maxWidth: 340 }}
          header={
            <SideNavHeading
              heading={s.product}
              subheading={s.promiseShort}
              icon={<MuteScrollMark size={32} />}
            />
          }
          footer={
            <SideNavSection title={s.navMore} isHeaderHidden>
              {item("help", s.navHelp, HelpIcon)}
              {item("settings", s.navSettings, SettingsIcon, screen === "settings" || screen === "repair")}
            </SideNavSection>
          }
        >
          <SideNavSection title={s.navMain} isHeaderHidden>
            {item("home", s.navHome, HomeIcon)}
            {item("add", s.navAdd, AddIcon)}
            {item("search", s.navSearch, SearchIcon)}
            {item("ask", s.navAsk, AskIcon)}
            {item("chatbot", s.navChatbot, ProfileIcon)}
            {item("libraries", s.navLibraries, LibraryIcon, screen === "libraries" || screen === "reader")}
            {item("connect", s.navConnect, ConnectIcon)}
            {item("components", s.navComponents, DownloadIcon)}
          </SideNavSection>
        </SideNav>
      }
    >
      <Layout
        height="fill"
        contentWidth={contentWidthFor(screen)}
        content={
          <LayoutContent padding={6}>
            <AppNotices onRepair={() => go("repair")} onConnect={() => go("connect")} />
            {screen === "home" ? (
              <Home
                onAdd={() => go("add")}
                onSearch={() => go("search")}
                onAsk={() => go("ask")}
                onConnect={() => go("connect")}
                onComponents={() => go("components")}
                onOpen={openReader}
                onRepair={() => go("repair")}
              />
            ) : null}
            {screen === "add" ? <AddTranscripts /> : null}
            {screen === "search" ? (
              <Search onOpen={openReader} initialLibrary={scopeLibrary} initialQuery={searchText} />
            ) : null}
            {screen === "ask" ? (
              <Ask
                onOpen={openReader}
                initialLibrary={scopeLibrary}
                onComponents={() => go("components")}
                onSearch={(text) => {
                  go("search");
                  setSearchText(text);
                }}
              />
            ) : null}
            {screen === "chatbot" ? <Chatbot /> : null}
            {screen === "libraries" ? (
              <Libraries
                onOpen={openReader}
                onSearch={(id) => goScoped("search", id)}
                onAsk={(id) => goScoped("ask", id)}
              />
            ) : null}
            {screen === "reader" && selected ? (
              <Reader
                transcriptId={selected.id}
                title={selected.title}
                openAt={openAt}
                onBack={() => {
                  clearTranscript();
                  setScreen("libraries");
                }}
                onAsk={() => go("ask")}
              />
            ) : null}
            {screen === "connect" ? <Connect /> : null}
            {screen === "components" ? <Components /> : null}
            {screen === "help" ? <Help onRepair={() => go("repair")} /> : null}
            {screen === "repair" ? (
              <Repair
                problem={initialScreen === "repair" ? startupProblem : null}
                problemKind={initialScreen === "repair" ? startupProblemKind : null}
                isSafeMode={safeMode}
                isStartupProblem={initialScreen === "repair" && !safeMode}
                onThemeChange={onThemeChange}
              />
            ) : null}
            {screen === "settings" ? (
              <Settings
                onThemeChange={onThemeChange}
                onRepair={() => go("repair")}
                onHelp={() => go("help")}
                onComponents={() => go("components")}
              />
            ) : null}
          </LayoutContent>
        }
        footer={<StatusFooter onComponents={() => go("components")} />}
      />
      <AssistantPrompt />
      <CommandPaletteHost
        isOpen={paletteOpen}
        onOpenChange={setPaletteOpen}
        onChoose={(id) => {
          if (isScreen(id) && id !== "reader") {
            go(id);
          }
        }}
      />
    </AppShell>
  );
}

export default ShellSideNav;
