const KEY = "ms_handed_link";

/**
 * Remembers, for this tab, that the person sent this link from the homepage form. Only then does /try start it
 * without another click: an address alone can come from any site, and starting a link uses credits.
 */
export function handLink(link: string): void {
  try {
    window.sessionStorage.setItem(KEY, link);
  } catch {
    // Storage is blocked: /try shows the link in its form instead.
  }
}

/** The link the homepage form sent, once. */
export function takeHandedLink(): string | null {
  try {
    const link = window.sessionStorage.getItem(KEY);
    window.sessionStorage.removeItem(KEY);
    return link;
  } catch {
    return null;
  }
}
