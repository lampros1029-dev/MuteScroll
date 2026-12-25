/**
 * The MuteScroll stage: a dark stage with a paper sheet (ULTRAPLAN 6.1), used
 * by onboarding, the health splash and the download panel. Built only from
 * nested Astryx Themes and components, so every colour is a theme token.
 */
import { createContext, useContext, type ReactNode } from "react";
import { AppShell } from "@astryxdesign/core/AppShell";
import { Card } from "@astryxdesign/core/Card";
import { useMediaQuery } from "@astryxdesign/core/hooks";
import { Layout, LayoutContent } from "@astryxdesign/core/Layout";
import { Theme } from "@astryxdesign/core/theme";
import { defaultThemeSlug, themes } from "../../astryx-themes";
import type { ThemeMode } from "../theme";

const ThemeModeContext = createContext<ThemeMode>("system");

export function ThemeModeProvider({ mode, children }: { mode: ThemeMode; children: ReactNode }) {
  return <ThemeModeContext.Provider value={mode}>{children}</ThemeModeContext.Provider>;
}

/** The user's choice (Settings → Theme). */
export function useThemeMode(): ThemeMode {
  return useContext(ThemeModeContext);
}

/** Light or dark after "Same as Windows" is resolved. */
export function useResolvedMode(): "light" | "dark" {
  const mode = useThemeMode();
  const prefersDark = useMediaQuery("(prefers-color-scheme: dark)");
  if (mode === "light" || mode === "dark") {
    return mode;
  }
  return prefersDark ? "dark" : "light";
}

const theme = themes[defaultThemeSlug];

/** Full-window dark stage with a centred, readable column. AppShell supplies the main landmark and the skip link. */
export function StageScreen({ children, width = 760 }: { children: ReactNode; width?: number }) {
  return (
    <Theme theme={theme} mode="dark">
      <AppShell contentPadding={0}>
        <Layout
          height="fill"
          contentWidth={width}
          content={
            <LayoutContent padding={6}>
              {children}
            </LayoutContent>
          }
        />
      </AppShell>
    </Theme>
  );
}

/** A paper sheet on the stage. It follows the user's light or dark choice. */
export function PaperSheet({ children, padding = 6 }: { children: ReactNode; padding?: 4 | 5 | 6 }) {
  const mode = useResolvedMode();
  return (
    <Theme theme={theme} mode={mode}>
      <Card padding={padding} width="100%">
        {children}
      </Card>
    </Theme>
  );
}

/** A dark stage band inside a page (the download panel header). */
export function StagePanel({ children }: { children: ReactNode }) {
  return (
    <Theme theme={theme} mode="dark">
      <Card padding={5} width="100%">
        {children}
      </Card>
    </Theme>
  );
}
