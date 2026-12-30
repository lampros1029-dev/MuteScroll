import { notFound } from "next/navigation";

import { manifestResponse } from "../../../lib/desktop-manifest";
import { SIGNED_MANIFEST } from "../../../lib/desktop-manifest-data";

/** The minisign signature of /desktop/components.json. Read on every request. */
export function GET(): Response {
  const response = manifestResponse("minisig", process.env, SIGNED_MANIFEST);
  if (response === null) notFound();
  return response;
}
