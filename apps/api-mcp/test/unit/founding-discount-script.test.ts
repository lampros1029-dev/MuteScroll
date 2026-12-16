import { execFile } from "node:child_process";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const SCRIPT = fileURLToPath(new URL("../../../../scripts/create-founding-discount.mjs", import.meta.url));
const PRICES = "pro_month=pri_promonth,pro_year=pri_proyear,founding=pri_found";
const SANDBOX_KEY = "pdl_sdbx_apikey_test";
const LIVE_KEY = "pdl_live_apikey_test";

const BODY = {
  description: "Founding Pass, first 100 members",
  type: "percentage",
  amount: "33.61",
  code: "MUTESCROLL100",
  enabled_for_checkout: true,
  usage_limit: 100,
  recur: true,
  restrict_to: ["pri_proyear"],
};

interface Run {
  readonly code: number;
  readonly out: string;
  readonly calls: { readonly url: string; readonly method: string; readonly body: unknown }[];
}

/** Runs the real script in its own process, with `fetch` replaced before it loads. Nothing reaches Paddle. */
function run(args: string[], env: Record<string, string>, existing: unknown[] = [], createStatus = 201): Promise<Run> {
  const stub = `
    globalThis.fetch = async (url, init = {}) => {
      const method = init.method ?? "GET";
      console.log("CALL " + JSON.stringify({ url, method, body: init.body === undefined ? null : JSON.parse(init.body) }));
      if (method === "GET") return Response.json({ data: ${JSON.stringify(existing)} });
      if (${createStatus} !== 201) return Response.json({ error: { code: "discount_code_conflict", detail: "super-secret-body" } }, { status: ${createStatus} });
      return Response.json({ data: { id: "dsc_created1", status: "active" } }, { status: 201 });
    };`;
  const preload = `data:text/javascript,${encodeURIComponent(stub)}`;
  const { SystemRoot, PATH } = process.env;
  const clean = { ...(SystemRoot === undefined ? {} : { SystemRoot }), ...(PATH === undefined ? {} : { PATH }), ...env };
  return new Promise((resolve) => {
    execFile(process.execPath, ["--import", preload, SCRIPT, ...args], { env: clean }, (error, stdout, stderr) => {
      const lines = stdout.split("\n");
      resolve({
        code: error === null ? 0 : 1,
        out: `${lines.filter((line) => !line.startsWith("CALL ")).join("\n")}${stderr}`,
        calls: lines.filter((line) => line.startsWith("CALL ")).map((line) => JSON.parse(line.slice(5)) as Run["calls"][number]),
      });
    });
  });
}

describe("scripts/create-founding-discount.mjs", { timeout: 30_000 }, () => {
  it("prints the request and writes nothing by default, with or without a key", async () => {
    const bare = await run([], { PADDLE_PRICE_IDS: PRICES });
    expect(bare.code).toBe(0);
    expect(bare.calls).toEqual([]);
    expect(JSON.parse(bare.out.slice(bare.out.indexOf("{"), bare.out.lastIndexOf("}") + 1))).toEqual(BODY);

    const keyed = await run([], { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: SANDBOX_KEY });
    expect(keyed.code).toBe(0);
    expect(keyed.calls.map((call) => call.method)).toEqual(["GET"]);
    expect(keyed.out).toContain("Dry run");
    expect(keyed.out).not.toContain(SANDBOX_KEY);
  });

  it("looks the code up, then creates the discount, with --apply", async () => {
    const made = await run(["--apply"], { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: SANDBOX_KEY });
    expect(made.code).toBe(0);
    expect(made.calls).toEqual([
      { url: "https://sandbox-api.paddle.com/discounts?code=MUTESCROLL100&status=active,archived", method: "GET", body: null },
      { url: "https://sandbox-api.paddle.com/discounts", method: "POST", body: BODY },
    ]);
    expect(made.out).toContain("PROMO_FOUNDING_DISCOUNT_ID=dsc_created1");
    expect(made.out).not.toContain(SANDBOX_KEY);
  });

  it("stops when the code already exists", async () => {
    const stopped = await run(["--apply"], { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: SANDBOX_KEY }, [{ id: "dsc_old1", status: "archived" }]);
    expect(stopped.code).toBe(1);
    expect(stopped.calls.map((call) => call.method)).toEqual(["GET"]);
    expect(stopped.out).toContain("dsc_old1");
  });

  it("does not call Paddle with a live key unless --live is given", async () => {
    const env = { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: LIVE_KEY };
    const refused = await run(["--apply"], env);
    expect(refused.code).toBe(1);
    expect(refused.calls).toEqual([]);
    expect((await run([], env)).calls).toEqual([]);
    const live = await run(["--apply", "--live"], env);
    expect(live.calls.map((call) => new URL(call.url).host)).toEqual(["api.paddle.com", "api.paddle.com"]);
    expect(`${refused.out}${live.out}`).not.toContain(LIVE_KEY);
  });

  it("fails without a Pro yearly price, without a key to write with, on an unknown option, and on a Paddle error", async () => {
    expect((await run([], { PADDLE_PRICE_IDS: "pro=pri_pro" })).code).toBe(1);
    expect((await run(["--apply"], { PADDLE_PRICE_IDS: PRICES })).code).toBe(1);
    expect((await run(["--aply"], { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: SANDBOX_KEY })).calls).toEqual([]);
    const failed = await run(["--apply"], { PADDLE_PRICE_IDS: PRICES, PADDLE_API_KEY: SANDBOX_KEY }, [], 409);
    expect(failed.code).toBe(1);
    expect(failed.out).toContain("discount_code_conflict");
    expect(failed.out).not.toContain("super-secret-body");
  });
});
