import { notFound } from "next/navigation";

import { DESKTOP_RELEASE, latestJsonResponse } from "../../../lib/desktop-release";

/**
 * Tauri update feed for MuteScroll Desktop (plan 7.5), built from `lib/desktop-release.ts`.
 * GET Route Handlers are not cached by default, so the flags are read on every request.
 */
export function GET(): Response {
  const response = latestJsonResponse(process.env, DESKTOP_RELEASE);
  if (response === null) notFound();
  return response;
}
