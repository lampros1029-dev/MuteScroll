import { useEffect, useState } from "react";
import { Heading } from "@astryxdesign/core/Heading";
import { Selector } from "@astryxdesign/core/Selector";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { Settings as SettingsState } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { applyDocumentLanguage, saveTheme, storedLanguage, type ThemeMode } from "../theme";
import { Advanced } from "./Advanced";

const THEME_OPTIONS = [
  { value: "system", label: copy.themeSystem },
  { value: "light", label: copy.themeLight },
  { value: "dark", label: copy.themeDark },
];

const LANGUAGE_OPTIONS = [
  { value: "en", label: copy.onboardingEnglish },
  { value: "el", label: copy.onboardingGreek },
];

type SettingsProps = {
  onThemeChange?: (theme: ThemeMode) => void;
};

export function Settings({ onThemeChange }: SettingsProps) {
  const [theme, setTheme] = useState<string>("system");
  const [language, setLanguage] = useState(storedLanguage);

  useEffect(() => {
    void invokeCommand<SettingsState>("settings_get").then((settings) => {
      setTheme(settings.theme);
    });
  }, []);

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.settingsTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.settingsBody} {copy.settingsPrivacy}
      </Text>
      <Selector
        label={copy.settingsLanguage}
        options={LANGUAGE_OPTIONS}
        value={language}
        width="100%"
        onChange={(value) => {
          if (value !== "en" && value !== "el") {
            return;
          }
          setLanguage(value);
          window.localStorage.setItem("ms_desktop_language", value);
          applyDocumentLanguage(value);
        }}
      />
      <Selector
        label={copy.themeLabel}
        options={THEME_OPTIONS}
        value={theme}
        width="100%"
        onChange={(value) => {
          if (value !== "system" && value !== "light" && value !== "dark") {
            return;
          }
          setTheme(value);
          saveTheme(value);
          onThemeChange?.(value);
          void invokeCommand<SettingsState>("settings_set", { theme: value });
        }}
      />
      <Advanced />
    </VStack>
  );
}
