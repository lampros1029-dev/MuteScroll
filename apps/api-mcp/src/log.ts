export type LogValue = string | number | boolean | null;

/**
 * One JSON line per event. Callers pass ids, status codes and counts only:
 * never URLs, tokens, IP addresses, file names or upstream error text.
 *
 * `message` is what a log viewer that parses JSON lines shows as the line's text (Railway shows
 * an empty line without it). It is the event name followed by the same fields as `key=value`.
 */
export function logEvent(event: string, fields: Readonly<Record<string, LogValue>> = {}): void {
  const pairs = Object.entries(fields).map(([key, value]) => ` ${key}=${String(value)}`);
  console.log(JSON.stringify({ time: new Date().toISOString(), level: "info", message: `${event}${pairs.join("")}`, event, ...fields }));
}
