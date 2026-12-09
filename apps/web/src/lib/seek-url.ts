/**
 * A link that opens the source video at a given second, for hosts whose links take a start time.
 * Returns null when the host has no known start-time form: the timestamp then stays a link to its own
 * line on the page. Only http(s) links are ever returned.
 */
export function seekUrl(source: string | null | undefined, seconds: number): string | null {
  if (source === null || source === undefined || !Number.isFinite(seconds)) return null;
  let url: URL;
  try {
    url = new URL(source);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const at = Math.max(0, Math.floor(seconds));
  const host = url.hostname.toLowerCase().replace(/^www\./, "");

  if (host === "youtu.be") {
    const id = url.pathname.slice(1).split("/")[0] ?? "";
    return id === "" ? null : watchUrl(id, at);
  }
  if (host === "youtube.com" || host === "m.youtube.com" || host === "music.youtube.com") {
    if (url.pathname === "/watch") {
      const id = url.searchParams.get("v");
      return id === null || id === "" ? null : watchUrl(id, at);
    }
    const match = /^\/(shorts|live|embed)\/([^/?#]+)/.exec(url.pathname);
    return match?.[2] === undefined ? null : watchUrl(match[2], at);
  }
  if (host === "vimeo.com" || host === "player.vimeo.com") {
    url.hash = `t=${at}s`;
    return url.toString();
  }
  return null;
}

function watchUrl(id: string, at: number): string {
  const url = new URL("https://www.youtube.com/watch");
  url.searchParams.set("v", id);
  url.searchParams.set("t", `${at}s`);
  return url.toString();
}
