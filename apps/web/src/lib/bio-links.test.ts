import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { PHASE_PRODUCTION_SERVER } from "next/constants";
import { describe, expect, it } from "vitest";

import nextConfig, { BIO_LINKS } from "../../next.config";

const appDir = fileURLToPath(new URL("../app/", import.meta.url));

describe("short bio links", () => {
  it("send each short path to /try with its UTM tags, as a temporary redirect", async () => {
    const redirects = (await nextConfig(PHASE_PRODUCTION_SERVER).redirects?.()) ?? [];
    expect(redirects).toHaveLength(BIO_LINKS.length + 1);
    for (const { path, utmSource } of BIO_LINKS) {
      const rule = redirects.find((entry) => entry.source === path);
      expect(rule, path).toBeDefined();
      expect(rule?.permanent).toBe(false);
      const target = new URL(rule?.destination ?? "", "https://mutescroll.xyz");
      expect(target.pathname).toBe("/try");
      expect(Object.fromEntries(target.searchParams)).toEqual({
        utm_source: utmSource,
        utm_medium: "bio",
        utm_campaign: "bio",
      });
    }
  });

  it("come after one rule that moves www to the main host and leaves the API alone", async () => {
    const [www] = (await nextConfig(PHASE_PRODUCTION_SERVER).redirects?.()) ?? [];
    expect(www).toMatchObject({
      source: "/:path((?!api/).*)",
      has: [{ type: "host", value: "www.mutescroll.xyz" }],
      destination: "https://mutescroll.xyz/:path",
    });
  });

  it("use paths no page already owns", () => {
    const paths = BIO_LINKS.map(({ path }) => path);
    expect(new Set(paths).size).toBe(paths.length);
    for (const path of paths) {
      expect(path).toMatch(/^\/[a-z]{2}$/);
      expect(existsSync(`${appDir}${path.slice(1)}`), path).toBe(false);
    }
  });
});
