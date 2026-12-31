/**
 * The app's language, one choice from six, each written in its own language so a person finds
 * theirs on a screen they cannot read. Onboarding and Settings show it; the choice applies at
 * once and goes to `settings_set`, because the core writes some texts itself (tray, dialogs).
 */
import { Selector } from "@astryxdesign/core/Selector";
import { invokeCommand } from "../ipc/client";
import { isLanguage, LANGUAGES } from "../languages";
import { saveLanguage, useUiLanguage } from "./theme";

const OPTIONS = LANGUAGES.map(({ code, name }) => ({ value: code, label: name }));

type LanguagePickerProps = {
  label: string;
  /** Onboarding has no room for the label; screen readers still get it. */
  isLabelHidden?: boolean;
};

export function LanguagePicker({ label, isLabelHidden = false }: LanguagePickerProps) {
  const language = useUiLanguage();
  return (
    <Selector
      label={label}
      isLabelHidden={isLabelHidden}
      options={OPTIONS}
      value={language}
      onChange={(value) => {
        if (isLanguage(value)) {
          saveLanguage(value);
          void invokeCommand("settings_set", { language: value }).catch(() => undefined);
        }
      }}
    />
  );
}
