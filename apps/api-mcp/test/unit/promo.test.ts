import { describe, expect, it } from "vitest";

import { effectivePlan, hasUnlimitedCredits } from "../../src/accounts/entitlement.js";
import { MemoryUserStore } from "../../src/accounts/memory-stores.js";
import { MemoryPromoStore } from "../../src/accounts/promo-store.js";
import type { UserRecord } from "../../src/accounts/types.js";
import { normalizePromoCode } from "../../src/billing/promo-config.js";
import { loadConfig } from "../../src/config.js";

const NOW = Date.UTC(2026, 11, 16, 12);
const HASH = "a".repeat(64);

const BASE: UserRecord = {
  id: "usr_1",
  email: "one@example.test",
  passwordHash: "scrypt$unused",
  plan: "free",
  billingInterval: null,
  bonusCredits: 0,
  extraSeats: 0,
  emailVerifiedAt: null,
  createdAt: NOW,
  isOperator: false,
  promoUnlimited: false,
};

describe("promo configuration", () => {
  it("is off by default, with a cap of 50 accounts and 10 attempts", () => {
    expect(loadConfig({}, "linux").promo).toEqual({ unlimitedCode: undefined, unlimitedMaxAccounts: 50, founding: undefined, attemptsPerWindow: 10 });
  });

  it("reads both codes, symbols included", () => {
    const env = {
      PROMO_UNLIMITED_CODE: " Plum/Kite+77 ",
      PROMO_UNLIMITED_MAX_ACCOUNTS: "3",
      PROMO_FOUNDING_CODE: "MUTESCROLL100",
      PROMO_FOUNDING_DISCOUNT_ID: "dsc_abc123",
    };
    expect(loadConfig(env, "linux").promo).toMatchObject({
      unlimitedCode: "Plum/Kite+77",
      unlimitedMaxAccounts: 3,
      founding: { code: "MUTESCROLL100", discountId: "dsc_abc123" },
    });
  });

  it.each([
    [{ PROMO_FOUNDING_CODE: "MUTESCROLL100" }, "PROMO_FOUNDING_DISCOUNT_ID"],
    [{ PROMO_FOUNDING_DISCOUNT_ID: "dsc_abc123" }, "PROMO_FOUNDING_CODE"],
    [{ PROMO_FOUNDING_CODE: "MUTESCROLL100", PROMO_FOUNDING_DISCOUNT_ID: "bad-id-value" }, "PROMO_FOUNDING_DISCOUNT_ID"],
    [{ PROMO_UNLIMITED_CODE: "a+short" }, "PROMO_UNLIMITED_CODE"],
    [{ PROMO_UNLIMITED_CODE: "x+".repeat(40) }, "PROMO_UNLIMITED_CODE"],
    [{ PROMO_UNLIMITED_CODE: "mutescroll100", PROMO_FOUNDING_CODE: "MUTESCROLL100", PROMO_FOUNDING_DISCOUNT_ID: "dsc_abc123" }, "different codes"],
    [{ PROMO_UNLIMITED_MAX_ACCOUNTS: "-1" }, "PROMO_UNLIMITED_MAX_ACCOUNTS"],
  ])("rejects %j, names the variable and does not echo the value", (env: Record<string, string>, named) => {
    let message = "";
    try {
      loadConfig(env, "linux");
    } catch (error) {
      message = (error as Error).message;
    }
    expect(message).toContain(named);
    for (const value of Object.values(env)) if (value.length > 3) expect(message).not.toContain(value);
  });

  it("matches codes without regard to space and case, and keeps symbols", () => {
    expect(normalizePromoCode("  PLuM/kITe+77\n")).toBe("plum/kite+77");
    expect(normalizePromoCode("plumkite77")).not.toBe(normalizePromoCode("plum/kite+77"));
  });
});

describe("what the unlimited code grants", () => {
  it("lifts the credit limit for redeemed and operator accounts only", () => {
    expect(hasUnlimitedCredits(BASE)).toBe(false);
    expect(hasUnlimitedCredits({ ...BASE, plan: "team" })).toBe(false);
    expect(hasUnlimitedCredits({ ...BASE, promoUnlimited: true })).toBe(true);
    expect(hasUnlimitedCredits({ ...BASE, isOperator: true })).toBe(true);
  });

  it("applies at least Pro's limits and never lowers a Team plan", () => {
    expect((["free", "creator", "pro", "team"] as const).map((plan) => effectivePlan({ ...BASE, plan, promoUnlimited: true }))).toEqual(["pro", "pro", "pro", "team"]);
    expect((["free", "creator", "pro", "team"] as const).map((plan) => effectivePlan({ ...BASE, plan }))).toEqual(["free", "creator", "pro", "team"]);
  });
});

describe("MemoryPromoStore", () => {
  it("has the same rules as the Postgres store: cap, repeat, withdrawal and deletion", async () => {
    const users = new MemoryUserStore();
    const promos = new MemoryPromoStore(users);
    for (const id of ["usr_a", "usr_b"]) await users.create({ id, email: `${id}@example.test`, passwordHash: "x", plan: "free", createdAt: NOW });
    const redeem = (userId: string) => promos.redeemUnlimited({ codeHash: HASH, userId, maxAccounts: 1, now: NOW });
    expect(await redeem("usr_missing")).toBe("unknown_user");
    expect(await redeem("usr_a")).toBe("granted");
    expect(await redeem("usr_a")).toBe("already");
    expect(await redeem("usr_b")).toBe("full");
    users.markPromoUnlimited("usr_a", false);
    expect(await redeem("usr_a")).toBe("withdrawn");
    expect((await users.findById("usr_a"))?.promoUnlimited).toBe(false);
    await users.delete("usr_a");
    expect(await redeem("usr_b")).toBe("granted");
  });
});
