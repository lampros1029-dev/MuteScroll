export type ThemeMode = "system" | "light" | "dark";

const THEME_KEY = "ms_desktop_theme";
const LANGUAGE_KEY = "ms_desktop_language";

export function storedTheme(): ThemeMode {
  try {
    const value = window.localStorage.getItem(THEME_KEY);
    if (value === "light" || value === "dark" || value === "system") {
      return value;
    }
  } catch {
    return "system";
  }
  return "system";
}

export function saveTheme(theme: ThemeMode) {
  try {
    window.localStorage.setItem(THEME_KEY, theme);
  } catch {
    // Preview still applies the in-memory theme.
  }
}

export function storedLanguage(): "en" | "el" {
  try {
    return window.localStorage.getItem(LANGUAGE_KEY) === "el" ? "el" : "en";
  } catch {
    return "en";
  }
}

export function applyDocumentLanguage(language: "en" | "el" = storedLanguage()) {
  document.documentElement.lang = language;
}
