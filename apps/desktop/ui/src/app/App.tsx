import { useCallback, useEffect, useState } from "react";
import { Theme } from "@astryxdesign/core/theme";
import { defaultThemeSlug, themes } from "../astryx-themes";
import type { Settings } from "../ipc/bindings";
import { invokeCommand } from "../ipc/client";
import { LibraryProvider } from "./library";
import { Onboarding } from "./screens/Onboarding";
import { Splash } from "./screens/Splash";
import { ShellSideNav } from "./shell/page";
import { applyDocumentLanguage, saveTheme, storedTheme, type ThemeMode } from "./theme";

function onboarded(): boolean {
  try {
    return window.localStorage.getItem("ms_desktop_onboarded") === "1";
  } catch {
    return false;
  }
}

export function App() {
  const [checked, setChecked] = useState(false);
  const [ready, setReady] = useState(onboarded);
  const [theme, setTheme] = useState<ThemeMode>(storedTheme);
  const markChecked = useCallback(() => setChecked(true), []);

  useEffect(() => {
    applyDocumentLanguage();
    void invokeCommand<Settings>("settings_get").then((settings) => {
      setTheme(settings.theme);
      saveTheme(settings.theme);
    });
  }, []);

  return (
    <Theme theme={themes[defaultThemeSlug]} mode={theme}>
      <LibraryProvider>
        {!checked ? (
          <Splash onReady={markChecked} />
        ) : ready ? (
          <ShellSideNav onThemeChange={setTheme} />
        ) : (
          <Onboarding onDone={() => setReady(true)} />
        )}
      </LibraryProvider>
    </Theme>
  );
}
