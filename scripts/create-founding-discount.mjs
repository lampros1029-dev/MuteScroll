/**
 * Creates the Paddle discount behind the Founding Pass code: Pro yearly ($119) at $79, on every renewal,
 * for the first 100 uses.
 *
 *   node scripts/create-founding-discount.mjs                  prints the request and writes nothing
 *   node scripts/create-founding-discount.mjs --apply          creates it (sandbox key)
 *   node scripts/create-founding-discount.mjs --apply --live   creates it (live key)
 *
 * Reads PADDLE_API_KEY and PADDLE_PRICE_IDS from the environment only, and never prints the key. A live key
 * is not used for any call without --live. It first looks the code up and stops if a discount already has it.
 */

const CODE = "MUTESCROLL100";
const SANDBOX = "https://sandbox-api.paddle.com";
const LIVE = "https://api.paddle.com";
const FLAGS = new Set(["--apply", "--live"]);

class ScriptError extends Error {}

function proYearPriceId(raw) {
  for (const part of (raw ?? "").split(",")) {
    const [key, id] = part.split("=").map((piece) => piece.trim());
    if (key === "pro_year" && /^pri_[A-Za-z0-9]+$/.test(id ?? "")) return id;
  }
  throw new ScriptError("PADDLE_PRICE_IDS has no pro_year price id.");
}

function discountBody(priceId) {
  return {
    description: "Founding Pass, first 100 members",
    type: "percentage",
    // 119.00 x 0.3361 = 39.9959, so 40.00 off once rounded to cents.
    amount: "33.61",
    code: CODE,
    enabled_for_checkout: true,
    usage_limit: 100,
    recur: true,
    restrict_to: [priceId],
  };
}

/** Paddle's documented error code, or the HTTP status. The response body is not printed. */
async function call(base, key, path, init = {}) {
  const response = await fetch(`${base}${path}`, {
    ...init,
    headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
    signal: AbortSignal.timeout(20_000),
  });
  const payload = await response.json().catch(() => undefined);
  if (!response.ok) {
    const code = payload?.error?.code;
    throw new ScriptError(`Paddle answered ${response.status}${typeof code === "string" && /^[a-z_]{1,80}$/.test(code) ? ` ${code}` : ""}.`);
  }
  return payload?.data;
}

async function main(args) {
  const unknown = args.find((arg) => !FLAGS.has(arg));
  if (unknown !== undefined) throw new ScriptError(`Unknown option ${unknown}. Use --apply and --live.`);
  const apply = args.includes("--apply");
  const key = process.env.PADDLE_API_KEY?.trim() ?? "";
  const body = discountBody(proYearPriceId(process.env.PADDLE_PRICE_IDS));

  if (key === "" && apply) throw new ScriptError("PADDLE_API_KEY is not set.");
  // The same rule as the API: only a key that contains sdbx is a sandbox key.
  const live = !key.includes("sdbx");
  if (key !== "" && live && !args.includes("--live")) {
    if (apply) throw new ScriptError("This is a live key. Add --live to write to the live account.");
    console.log("Live key without --live: Paddle was not asked whether the code exists.");
  } else if (key !== "") {
    const existing = await call(live ? LIVE : SANDBOX, key, `/discounts?code=${CODE}&status=active,archived`);
    if (!Array.isArray(existing)) throw new ScriptError("Paddle sent a list this script cannot read.");
    if (existing.length > 0) {
      const [found] = existing;
      throw new ScriptError(`A discount with the code ${CODE} already exists: ${found?.id} (${found?.status}). Nothing was created.`);
    }
  }

  console.log(`POST ${live ? LIVE : SANDBOX}/discounts`);
  console.log(JSON.stringify(body, null, 2));
  if (!apply) {
    console.log("Dry run: nothing was written. Add --apply to create it.");
    return;
  }
  const created = await call(live ? LIVE : SANDBOX, key, "/discounts", { method: "POST", body: JSON.stringify(body) });
  if (typeof created?.id !== "string") throw new ScriptError("Paddle did not return a discount id. Check the dashboard before running this again.");
  console.log(`Created ${created.id} (${created.status}). Set on the API service:`);
  console.log(`PROMO_FOUNDING_CODE=${CODE}`);
  console.log(`PROMO_FOUNDING_DISCOUNT_ID=${created.id}`);
}

try {
  await main(process.argv.slice(2));
} catch (error) {
  // Only this script's own messages are shown. A fetch failure is named by class, so no request detail leaks.
  console.error(error instanceof ScriptError ? error.message : `Failed: ${error instanceof Error ? error.name : "unknown error"}`);
  process.exitCode = 1;
}
