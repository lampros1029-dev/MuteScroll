import { readdirSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import { umamiConfigScript, umamiWebsiteId } from "./umami";

describe("umami website id", () => {
  it("accepts a website id and ignores an empty or unsafe value", () => {
    expect(umamiWebsiteId("  abcdef01-2345-6789-abcd-ef0123456789 ")).toBe("abcdef01-2345-6789-abcd-ef0123456789");
    expect(umamiWebsiteId(undefined)).toBeUndefined();
    expect(umamiWebsiteId("")).toBeUndefined();
    expect(umamiWebsiteId("https://evil.example/script.js")).toBeUndefined();
  });
});

interface Payload {
  readonly [key: string]: unknown;
}

interface UmamiConfig {
  readonly websiteId: string;
  readonly beforeSend: (type: string, payload: Payload) => Payload;
}

const WEBSITE_ID = "abcdef01-2345-6789-abcd-ef0123456789";

/** Runs the inline script the way the browser does, and returns the settings Umami then reads. */
function config(): UmamiConfig {
  const scope: { umamiConfig?: UmamiConfig } = {};
  new Function("window", umamiConfigScript(WEBSITE_ID))(scope);
  if (scope.umamiConfig === undefined) throw new Error("window.umamiConfig is not set");
  return scope.umamiConfig;
}

const sent = (url: unknown, referrer: unknown = "") => config().beforeSend("event", { website: WEBSITE_ID, title: "t", url, referrer });

describe("what Umami gets of an address", () => {
  it("sets the website id beside the cleaning, so Umami never runs without it", () => {
    expect(config().websiteId).toBe(WEBSITE_ID);
  });

  it("keeps the page and the campaign tags", () => {
    const tags = "utm_source=x&utm_medium=post&utm_campaign=jan&utm_content=a+b&utm_term=c";
    expect(sent(`https://mutescroll.xyz/pricing?${tags}`)).toEqual({
      website: WEBSITE_ID,
      title: "t",
      url: `https://mutescroll.xyz/pricing?${tags}`,
      referrer: "",
    });
    expect(sent("https://mutescroll.xyz/").url).toBe("https://mutescroll.xyz/");
  });

  it.each([
    ["the visitor's video link and job", "/try?url=https%3A%2F%2Fvideo.example%2Fwatch%3Fv%3Dabc&job=job_123", "/try"],
    ["a reset token", "/reset-password?token=SECRET", "/reset-password"],
    ["a verification token", "/verify-email?token=SECRET", "/verify-email"],
    ["a team invitation", "/team/join?token=SECRET", "/team/join"],
    ["an invitation inside another address", "/login?next=%2Fteam%2Fjoin%3Ftoken%3DSECRET", "/login"],
    ["a sign-in request", "/connect?client_id=c&redirect_uri=https%3A%2F%2Fa.example&code_challenge=SECRET&state=s", "/connect"],
    ["a payment", "/checkout?_ptxn=txn_1", "/checkout"],
    ["what follows #", "/try#token=SECRET", "/try"],
  ])("drops %s", (_what, address, page) => {
    expect(sent(`https://mutescroll.xyz${address}`).url).toBe(`https://mutescroll.xyz${page}`);
    // Umami sends a referrer on our own site as a path.
    expect(sent("https://mutescroll.xyz/", address).referrer).toBe(page);
  });

  it("drops private parts beside campaign tags", () => {
    expect(sent("https://mutescroll.xyz/try?job=1&utm_source=x&URL=a&Token=b").url).toBe("https://mutescroll.xyz/try?utm_source=x");
    expect(sent("https://mutescroll.xyz/try?utm_secret=1&xutm_source=2&utm_source=x").url).toBe("https://mutescroll.xyz/try?utm_source=x");
  });

  it.each([
    ["a mail link whose ? was encoded", "/reset-password%3Ftoken=SECRET"],
    ["a video link typed after our address", "/https:/video.example/VIDEOID"],
    ["a token as a folder", "/team/join/SECRET"],
  ])("does not send the path of a page we do not have: %s", (_what, address) => {
    expect(sent(`https://mutescroll.xyz${address}?utm_source=x`).url).toBe("https://mutescroll.xyz/404?utm_source=x");
    expect(sent("https://mutescroll.xyz/", address).referrer).toBe("/404");
    expect(sent("https://mutescroll.xyz/", `https://www.mutescroll.xyz${address}`).referrer).toBe("https://www.mutescroll.xyz/404");
  });

  it("keeps the path of every page of the site", () => {
    const app = join(import.meta.dirname, "../app");
    const pages = readdirSync(app, { recursive: true, encoding: "utf8" })
      .map((file) => `/${file.replaceAll("\\", "/")}`)
      .filter((file) => file.endsWith("/page.tsx"))
      .map((file) => file.slice(0, -"/page.tsx".length) || "/");
    expect(pages.length).toBeGreaterThan(20);
    for (const page of pages) expect(sent(`https://mutescroll.xyz${page}`).url).toBe(`https://mutescroll.xyz${page}`);
  });

  it("keeps the page of a visit from another site, without its query or sign-in", () => {
    expect(sent("https://mutescroll.xyz/", "https://search.example/results?q=private+words&utm_source=y#x").referrer).toBe(
      "https://search.example/results",
    );
    expect(sent("https://mutescroll.xyz/", "https://name:pass@search.example/a").referrer).toBe("https://search.example/a");
    expect(sent("https://mutescroll.xyz/", "android-app://com.example.mail/").referrer).toBe("android-app://com.example.mail/");
  });

  it("never drops a visit, and sends no address it cannot read", () => {
    expect(sent("http://[broken?token=SECRET", "//?token=SECRET")).toMatchObject({ website: WEBSITE_ID, url: "/", referrer: "" });
    expect(sent("data:text/html,SECRET", "data:text/html,SECRET")).toMatchObject({ website: WEBSITE_ID, url: "/", referrer: "" });
    expect(sent(42, null)).toMatchObject({ website: WEBSITE_ID, url: "/", referrer: "" });
  });

  it("cleans every kind of message and keeps an event's own data", () => {
    const signup = config().beforeSend("event", { name: "signup", data: { utm_source: "x" }, url: "https://mutescroll.xyz/?ms_signed_up=1" });
    expect(signup).toEqual({ name: "signup", data: { utm_source: "x" }, url: "https://mutescroll.xyz/" });
    expect(config().beforeSend("performance", { url: "/try?job=1" })).toEqual({ url: "/try" });
  });
});
