import Script from "next/script";
import { Children, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { umamiConfigScript } from "../lib/umami";
import { UmamiScript } from "./umami-script";

const WEBSITE_ID = "abcdef01-2345-6789-abcd-ef0123456789";

afterEach(() => vi.unstubAllEnvs());

describe("the Umami script tag", () => {
  it("comes after the inline settings and does not carry the website id", () => {
    vi.stubEnv("NEXT_PUBLIC_UMAMI_WEBSITE_ID", WEBSITE_ID);
    const scripts = Children.toArray((UmamiScript() as ReactElement<{ children: ReactElement[] }>).props.children) as ReactElement<
      Record<string, unknown>
    >[];
    expect(scripts).toHaveLength(2);
    // next/script, not a plain tag: React does not run a plain inline script on a page it builds in the browser.
    expect(scripts[0]?.type).toBe(Script);
    expect(scripts[0]?.props["dangerouslySetInnerHTML"]).toEqual({ __html: umamiConfigScript(WEBSITE_ID) });
    expect(scripts[1]?.props["src"]).toBe("https://cloud.umami.is/script.js");
    // With the id on the tag, Umami would send whole addresses whenever the settings are missing.
    expect(JSON.stringify(scripts[1]?.props)).not.toContain(WEBSITE_ID);
  });

  it("is left out without a website id", () => {
    vi.stubEnv("NEXT_PUBLIC_UMAMI_WEBSITE_ID", "");
    expect(UmamiScript()).toBeNull();
  });
});
