import Script from "next/script";

import { umamiConfigScript, umamiWebsiteId } from "../lib/umami";

/**
 * Cookieless Umami Cloud page views. Omitted unless NEXT_PUBLIC_UMAMI_WEBSITE_ID is a website id.
 * `afterInteractive` is the Script strategy for analytics. `defer` matches Umami's snippet.
 * The inline script comes first: it holds the website id and cleans the addresses. Do not put the id on the tag.
 * It is a next/script too, because React does not run a plain inline script on a page it builds in the browser.
 */
export function UmamiScript() {
  const websiteId = umamiWebsiteId(process.env.NEXT_PUBLIC_UMAMI_WEBSITE_ID);
  if (websiteId === undefined) return null;
  return (
    <>
      <Script id="umami-config" strategy="afterInteractive" dangerouslySetInnerHTML={{ __html: umamiConfigScript(websiteId) }} />
      <Script defer src="https://cloud.umami.is/script.js" strategy="afterInteractive" />
    </>
  );
}
