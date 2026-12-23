import { useState } from "react";
import { AppShell } from "@astryxdesign/core/AppShell";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import {
  SideNav,
  SideNavHeading,
  SideNavItem,
  SideNavSection,
} from "@astryxdesign/core/SideNav";
import { HStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { ThemeMode } from "../theme";
import { useLibrary } from "../library";
import { CommandPaletteHost } from "../CommandPaletteHost";
import { AddTranscripts } from "../screens/AddTranscripts";
import { Advanced } from "../screens/Advanced";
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

type Screen =
  | "home"
  | "add"
  | "search"
  | "ask"
  | "libraries"
  | "connect"
  | "components"
  | "help"
  | "settings"
  | "advanced"
  | "reader"
  | "repair"
  | "chatbot";

type ShellProps = {
  onThemeChange?: (theme: ThemeMode) => void;
};

export function ShellSideNav({ onThemeChange }: ShellProps) {
  const [screen, setScreen] = useState<Screen>("home");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const { selected, openAt, openTranscript, clearTranscript } = useLibrary();

  function go(next: Screen) {
    clearTranscript();
    setScreen(next);
  }

  function openReader(id: string, timestamp?: string) {
    openTranscript(id, timestamp);
    setScreen("reader");
  }

  return (
    <AppShell
      contentPadding={0}
      sideNav={
        <SideNav
          collapsible
          resizable={{ defaultWidth: 260, minWidth: 220, maxWidth: 360 }}
          header={<SideNavHeading heading={copy.product} subheading={copy.promiseShort} />}
          footer={
            <SideNavSection title={copy.navAdvanced} isHeaderHidden>
              <SideNavItem
                label={copy.navSettings}
                icon="check"
                isSelected={screen === "settings"}
                onClick={() => go("settings")}
              />
              <SideNavItem
                label={copy.navHelp}
                icon="copy"
                isSelected={screen === "help"}
                onClick={() => go("help")}
              />
              <SideNavItem
                label={copy.navAdvanced}
                icon="wrench"
                collapsible={{ defaultIsCollapsed: true }}
                isSelected={screen === "advanced"}
              >
                <SideNavItem
                  label={copy.modelLabel}
                  isSelected={screen === "advanced"}
                  onClick={() => go("advanced")}
                />
              </SideNavItem>
            </SideNavSection>
          }
        >
          <SideNavSection title="Main" isHeaderHidden>
            <SideNavItem
              label={copy.navHome}
              icon="info"
              isSelected={screen === "home"}
              onClick={() => go("home")}
            />
            <SideNavItem
              label={copy.navAdd}
              icon="upload"
              isSelected={screen === "add"}
              onClick={() => go("add")}
            />
            <SideNavItem
              label={copy.navSearch}
              icon="search"
              isSelected={screen === "search"}
              onClick={() => go("search")}
            />
            <SideNavItem
              label={copy.navAsk}
              icon="microphone"
              isSelected={screen === "ask"}
              onClick={() => go("ask")}
            />
            <SideNavItem
              label={copy.navChatbot}
              icon="microphone"
              isSelected={screen === "chatbot"}
              onClick={() => go("chatbot")}
            />
            <SideNavItem
              label={copy.navLibraries}
              icon="viewColumns"
              isSelected={screen === "libraries" || screen === "reader"}
              onClick={() => go("libraries")}
            />
            <SideNavItem
              label={copy.navConnect}
              icon="externalLink"
              isSelected={screen === "connect"}
              onClick={() => go("connect")}
            />
            <SideNavItem
              label={copy.navComponents}
              icon="clock"
              isSelected={screen === "components"}
              onClick={() => go("components")}
            />
          </SideNavSection>
        </SideNav>
      }
    >
      <Layout
        height="fill"
        contentWidth={768}
        content={
          <LayoutContent padding={6}>
            {screen === "home" ? (
              <Home
                onAdd={() => go("add")}
                onSearch={() => go("search")}
                onAsk={() => go("ask")}
                onOpen={openReader}
              />
            ) : null}
            {screen === "add" ? <AddTranscripts /> : null}
            {screen === "search" ? <Search onOpen={openReader} /> : null}
            {screen === "ask" ? <Ask onOpen={openReader} /> : null}
            {screen === "chatbot" ? <Chatbot /> : null}
            {screen === "libraries" ? <Libraries onOpen={openReader} /> : null}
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
            {screen === "repair" ? <Repair /> : null}
            {screen === "settings" ? <Settings onThemeChange={onThemeChange} /> : null}
            {screen === "advanced" ? <Advanced /> : null}
          </LayoutContent>
        }
        footer={
          <LayoutFooter>
            <HStack gap={2} vAlign="center">
              <StatusDot variant="success" label={copy.statusSearch} />
              <Text color="secondary">{copy.statusSearch}</Text>
              <Text color="secondary">{copy.aboutLicense}</Text>
            </HStack>
          </LayoutFooter>
        }
      />
      <CommandPaletteHost
        isOpen={paletteOpen}
        onOpenChange={setPaletteOpen}
        onChoose={(id) => {
          if (
            id === "home" ||
            id === "add" ||
            id === "search" ||
            id === "ask" ||
            id === "chatbot" ||
            id === "libraries" ||
            id === "connect" ||
            id === "components" ||
            id === "help" ||
            id === "settings" ||
            id === "repair"
          ) {
            go(id);
          }
        }}
      />
    </AppShell>
  );
}

export default ShellSideNav;
