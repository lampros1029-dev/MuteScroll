/**
 * Safe-mode banner for Home and Settings (lane L5: `settings_get` reports `safe_mode` and
 * `safe_mode_banner`). The core writes the banner in its stored language; when the UI language
 * differs, the UI's own sentence is shown instead.
 */
import { useEffect, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { useCopy, type Copy } from "../copy";
import { toSettingsView, type SettingsView } from "../ipc/adapters";
import { invokeCommand } from "../ipc/client";
import { useUiLanguage } from "./theme";

/** Window event a screen sends after `settings_set`, so every `useSettingsView` reads again. */
export const SETTINGS_CHANGED_EVENT = "ms-settings-changed";

/** Tell the other screens (the footer, Components, Home) that settings changed. */
export function notifySettingsChanged(): void {
  window.dispatchEvent(new Event(SETTINGS_CHANGED_EVENT));
}

/**
 * `settings_get`, read on mount and again after any screen calls [`notifySettingsChanged`];
 * null until it answers (or when it fails).
 */
export function useSettingsView(): SettingsView | null {
  const [view, setView] = useState<SettingsView | null>(null);
  useEffect(() => {
    let cancelled = false;
    const read = () => {
      void invokeCommand<unknown>("settings_get")
        .then((raw) => {
          if (!cancelled) {
            setView(toSettingsView(raw));
          }
        })
        .catch(() => undefined);
    };
    read();
    window.addEventListener(SETTINGS_CHANGED_EVENT, read);
    return () => {
      cancelled = true;
      window.removeEventListener(SETTINGS_CHANGED_EVENT, read);
    };
  }, []);
  return view;
}

/** The banner sentence, or null when the app is not in safe mode. */
export function safeModeText(view: SettingsView | null, uiLanguage: string, copy: Copy): string | null {
  if (!view?.safeMode) {
    return null;
  }
  return view.safeModeBanner && (!view.language || view.language === uiLanguage) ? view.safeModeBanner : copy.safeModeFallback;
}

export function SafeModeBanner({ view, onRepair }: { view: SettingsView | null; onRepair?: () => void }) {
  const copy = useCopy();
  const language = useUiLanguage();
  const text = safeModeText(view, language, copy);
  if (!text) {
    return null;
  }
  return (
    <Banner
      status="warning"
      title={text}
      endContent={onRepair ? <Button label={copy.safeModeOpenRepair} variant="secondary" onClick={onRepair} /> : undefined}
    />
  );
}
