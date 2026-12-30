import { notFound } from "next/navigation";

import { manifestResponse } from "../../../lib/desktop-manifest";
import { SIGNED_MANIFEST } from "../../../lib/desktop-manifest-data";

/** The signed list that can block a faulty desktop version (plan 7.5). Read on every request. */
export function GET(): Response {
  const response = manifestResponse("json", process.env, SIGNED_MANIFEST);
  if (response === null) notFound();
  return response;
}
