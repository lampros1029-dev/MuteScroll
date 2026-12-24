/** Screens of the app frame, their readable widths and the keyboard shortcuts. */

export type Screen =
  | "home"
  | "add"
  | "search"
  | "ask"
  | "libraries"
  | "connect"
  | "components"
  | "help"
  | "settings"
  | "reader"
  | "repair"
  | "chatbot";

export const SCREENS: readonly Screen[] = [
  "home",
  "add",
  "search",
  "ask",
  "libraries",
  "connect",
  "components",
  "help",
  "settings",
  "reader",
  "repair",
  "chatbot",
];

export function isScreen(value: string): value is Screen {
  return (SCREENS as readonly string[]).includes(value);
}

/** Readable width per screen: prose stays narrow, lists and tables get room. */
export function contentWidthFor(screen: Screen): number {
  switch (screen) {
    case "libraries":
    case "components":
    case "connect":
    case "settings":
    case "repair":
      return 960;
    case "ask":
    case "reader":
    case "search":
      return 880;
    default:
      return 800;
  }
}

/** Screen the app frame opens on when onboarding hands over (Search, Reader at a found line, else Home). */
export function screenAfterOnboarding(exit: "search" | "home" | "reader"): Screen {
  switch (exit) {
    case "search":
      return "search";
    case "reader":
      return "reader";
    default:
      return "home";
  }
}

/**
 * A `mutescroll-desktop://open` link (or a search hit) asks for the Reader. The
 * shell remembers the last request it showed, so a remount does not reopen it.
 */
export function readerRequested(request: number, lastShown: number): boolean {
  return request > lastShown;
}

type KeyLike =Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey">;

/** Ctrl+N Ask, Ctrl+O Add transcripts, Ctrl+, Settings, F1 Help (6.11). Ctrl+K is the palette. */
export function shortcutTarget(event: KeyLike): Screen | null {
  if (event.key === "F1" && !event.ctrlKey && !event.altKey && !event.metaKey) {
    return "help";
  }
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) {
    return null;
  }
  switch (event.key.toLowerCase()) {
    case "n":
      return "ask";
    case "o":
      return "add";
    case ",":
      return "settings";
    default:
      return null;
  }
}
