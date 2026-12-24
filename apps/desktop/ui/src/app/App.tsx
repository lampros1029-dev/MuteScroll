import { useCallback, useEffect, useRef, useState } from "react";
import { InternationalizationProvider } from "@astryxdesign/core/i18n";
import elGR from "@astryxdesign/core/locales/el-GR.generated.js";
import { Theme } from "@astryxdesign/core/theme";
import { defaultThemeSlug, themes } from "../astryx-themes";
import type { Settings } from "../ipc/bindings";
import { invokeCommand } from "../ipc/client";
import { LibraryProvider, useLibrary } from "./library";
import { Onboarding, type OnboardingExit } from "./screens/Onboarding";
import { Splash, type HealthResult } from "./screens/Splash";
import { ComponentsProvider } from "./shell/components-store";
import { screenAfterOnboarding } from "./shell/navigation";
import { ShellSideNav, type Screen } from "./shell/page";
import { ThemeModeProvider } from "./shell/stage";
import {
  ensureLanguageStored,
  isThemeMode,
  saveTheme,
  storedTheme,
  astryxLocale,
  useUiLanguage,
  type ThemeMode,
} from "./theme";

const ONBOARDED_KEY = "ms_desktop_onboarded";

function onboarded(): boolean {
  try {
    return window.localStorage.getItem(ONBOARDED_KEY) === "1";
  } catch {
    return false;
  }
}

function markOnboarded() {
  try {
    window.localStorage.setItem(ONBOARDED_KEY, "1");
  } catch {
    // The preview keeps the in-memory state.
  }
}

type Phase =
  | { kind: "splash" }
  | { kind: "onboarding" }
  | { kind: "app"; screen: Screen; problem?: string | null; safeMode?: boolean };

/** Splash → onboarding (first start) → the app frame. Inside the providers, so a deep link can open the Reader. */
function Phases({ onThemeChange }: { onThemeChange: (theme: ThemeMode) => void }) {
  const [phase, setPhase] = useState<Phase>({ kind: "splash" });
  const { openRequest, selected } = useLibrary();
  const seenRequest = useRef(openRequest);

  // A `mutescroll-desktop://open` link during onboarding shows that line; onboarding resumes next start.
  useEffect(() => {
    if (openRequest === seenRequest.current) {
      return;
    }
    seenRequest.current = openRequest;
    if (phase.kind === "onboarding" && selected) {
      setPhase({ kind: "app", screen: "reader" });
    }
  }, [openRequest, phase.kind, selected]);

  const afterSplash = useCallback((health: HealthResult) => {
    if (!health.healthy) {
      setPhase({ kind: "app", screen: "repair", problem: health.message, safeMode: health.safeMode === true });
      return;
    }
    setPhase(onboarded() ? { kind: "app", screen: "home" } : { kind: "onboarding" });
  }, []);

  const finishOnboarding = useCallback((exit: OnboardingExit) => {
    markOnboarded();
    void invokeCommand("settings_set", { onboarded: true }).catch(() => undefined);
    setPhase({ kind: "app", screen: screenAfterOnboarding(exit) });
  }, []);

  return (
    <>
      {phase.kind === "splash" ? <Splash onDone={afterSplash} /> : null}
      {phase.kind === "onboarding" ? <Onboarding onDone={finishOnboarding} /> : null}
      {phase.kind === "app" ? (
        <ShellSideNav
          initialScreen={phase.screen}
          startupProblem={phase.problem ?? null}
          safeMode={phase.safeMode === true}
          onThemeChange={onThemeChange}
        />
      ) : null}
    </>
  );
}

/** Astryx's own strings (skip link, dialogs, menus, file input) follow the UI language. */
const ASTRYX_MESSAGES = { "el-GR": elGR };

export function App() {
  const [theme, setTheme] = useState<ThemeMode>(storedTheme);
  const language = useUiLanguage();

  useEffect(() => {
    const language = ensureLanguageStored();
    void invokeCommand<(Partial<Settings> & { language?: unknown }) | null>("settings_get")
      .then((settings) => {
        if (settings && isThemeMode(settings.theme)) {
          setTheme(settings.theme);
          saveTheme(settings.theme);
        }
        // The UI keeps the latest choice (or the Windows language on first start);
        // the stored setting follows it so the tray and notices speak the same language.
        if (settings && settings.language !== language) {
          void invokeCommand("settings_set", { language }).catch(() => undefined);
        }
      })
      .catch(() => undefined);
  }, []);

  const changeTheme = useCallback((next: ThemeMode) => {
    setTheme(next);
    saveTheme(next);
  }, []);

  return (
    <InternationalizationProvider locale={astryxLocale(language)} messages={ASTRYX_MESSAGES}>
      <Theme theme={themes[defaultThemeSlug]} mode={theme}>
        <ThemeModeProvider mode={theme}>
          <LibraryProvider>
            <ComponentsProvider>
              <Phases onThemeChange={changeTheme} />
            </ComponentsProvider>
          </LibraryProvider>
        </ThemeModeProvider>
      </Theme>
    </InternationalizationProvider>
  );
}
