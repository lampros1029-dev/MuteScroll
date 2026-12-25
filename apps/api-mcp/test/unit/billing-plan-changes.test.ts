import { createHmac } from "node:crypto";

import { describe, expect, it } from "vitest";

import { applySubscriptionChange, type ApplyResult } from "../../src/billing/apply-subscription.js";
import type { PaddleSubject, SubscriptionChange } from "../../src/billing/provider.js";
import { startTestServer, testConfig } from "../helpers/harness.js";
import { CUT_KINDS, cuttable, CutError, interrupted, type BillingStores, type Cut } from "../helpers/interrupted-stores.js";
import { openPostgresFixture, POSTGRES_AVAILABLE, STORE_MODES, type StoreFixture, type StoreMode } from "../helpers/postgres.js";

const TTL = { activeMs: 60_000, succeededMs: 60_000, accountSucceededMs: 120_000, failedMs: 60_000 };
const DAY = 86_400_000;
const NOW = Date.UTC(2026, 11, 20, 12);
const PERIOD_END = NOW + 30 * DAY;
const USER = "usr_buyer";
const SUBJECT: PaddleSubject = { subscriptionId: "sub_plan", customerId: "ctm_buyer", transactionId: null, checkoutNonce: null };

interface PlanState {
  readonly plan: string | undefined;
  readonly interval: string | null | undefined;
  /** A downgrade to free is waiting for the end of the paid period. */
  readonly endsLater: boolean;
}

const FREE: PlanState = { plan: "free", interval: null, endsLater: false };
const PRO: PlanState = { plan: "pro", interval: "month", endsLater: false };

const BUY_PRO: SubscriptionChange = { kind: "assign", userId: USER, plan: "pro", interval: "month", freeAt: null, subject: SUBJECT };
const MOVE_TO_TEAM: SubscriptionChange = { ...BUY_PRO, plan: "team", interval: "year" };
const CANCEL_LATER: SubscriptionChange = { ...BUY_PRO, freeAt: PERIOD_END };
const CANCEL_NOW: SubscriptionChange = { kind: "cancel", userId: USER, when: "immediate", effectiveAt: null, subject: SUBJECT };
const CANCEL_AT_PERIOD_END: SubscriptionChange = { ...CANCEL_NOW, when: "period_end", effectiveAt: PERIOD_END };

const SCENARIOS: readonly { name: string; before: readonly SubscriptionChange[]; from: PlanState; change: SubscriptionChange; to: PlanState }[] = [
  { name: "a first purchase", before: [], from: FREE, change: BUY_PRO, to: PRO },
  { name: "a move to a yearly plan", before: [BUY_PRO], from: PRO, change: MOVE_TO_TEAM, to: { plan: "team", interval: "year", endsLater: false } },
  { name: "a scheduled cancel", before: [BUY_PRO], from: PRO, change: CANCEL_LATER, to: { ...PRO, endsLater: true } },
  { name: "a withdrawn cancel", before: [CANCEL_LATER], from: { ...PRO, endsLater: true }, change: BUY_PRO, to: PRO },
  { name: "an immediate cancel", before: [CANCEL_LATER], from: { ...PRO, endsLater: true }, change: CANCEL_NOW, to: FREE },
  { name: "a cancel at period end", before: [BUY_PRO], from: PRO, change: CANCEL_AT_PERIOD_END, to: { ...PRO, endsLater: true } },
];

function deliver(stores: BillingStores, eventId: string, change: SubscriptionChange, occurredAt: number | null = null): Promise<ApplyResult> {
  return applySubscriptionChange(stores.users, stores.billingEvents, stores.billingLinks, eventId, change, NOW, { occurredAt });
}

/** True when the delivery failed, so Paddle sends it again. */
async function deliverCut(stores: BillingStores, cut: Cut, eventId: string, change: SubscriptionChange, occurredAt: number | null = null): Promise<boolean> {
  try {
    await deliver(interrupted(stores, cut), eventId, change, occurredAt);
    return false;
  } catch (error) {
    if (!(error instanceof CutError)) throw error;
    return true;
  }
}

async function planState(stores: BillingStores, userId = USER): Promise<PlanState> {
  const user = await stores.users.findById(userId);
  const waiting = await stores.billingEvents.dueFree(PERIOD_END);
  return { plan: user?.plan, interval: user?.billingInterval, endsLater: waiting.includes(userId) };
}

/** Every order the items can arrive in. */
function orders<T>(items: readonly T[]): T[][] {
  if (items.length < 2) return [[...items]];
  return items.flatMap((first, index) => orders(items.filter((_, other) => other !== index)).map((rest) => [first, ...rest]));
}

const same = (a: PlanState, b: PlanState): boolean => JSON.stringify(a) === JSON.stringify(b);

async function withBuyer<F extends StoreFixture>(open: () => Promise<F>, before: readonly SubscriptionChange[], run: (fixture: F) => Promise<void>): Promise<void> {
  const fixture = await open();
  try {
    await fixture.stores.users.create({ id: USER, email: "buyer@example.test", passwordHash: "x", plan: "free", createdAt: NOW });
    await fixture.stores.billingLinks.bind("sub_plan", USER);
    for (const [index, change] of before.entries()) await deliver(fixture.stores, `evt_before_${index}`, change);
    await run(fixture);
  } finally {
    await fixture.close();
  }
}

/** Runs `run` with a fresh buyer for store call 0, 1, 2... until a delivery gets through uncut. */
async function forEachCut(mode: StoreMode, before: readonly SubscriptionChange[], run: (stores: BillingStores, at: number) => Promise<boolean>): Promise<void> {
  let failed = true;
  for (let at = 0; failed; at++) {
    await withBuyer(() => mode.open(TTL, () => NOW), before, async ({ stores }) => {
      failed = await run(stores, at);
    });
  }
}

for (const mode of STORE_MODES) {
  describe(`plan changes (${mode.name} stores)`, () => {
    for (const { name, before, from, change, to } of SCENARIOS) {
      it.each(CUT_KINDS)(
        `applies ${name} when a delivery fails at any store call ($when, $lasts) and Paddle retries`,
        async ({ when, lasts }) => {
          const wrong: string[] = [];
          await forEachCut(mode, before, async (stores, at) => {
            expect(await planState(stores)).toEqual(from);
            const failed = await deliverCut(stores, { at, when, lasts }, "evt_1", change);
            const between = await planState(stores);
            if (!same(between, from) && !same(between, to)) wrong.push(`call ${at}, half applied: ${JSON.stringify(between)}`);
            await deliver(stores, "evt_1", change);
            const after = await planState(stores);
            if (!same(after, to)) wrong.push(`call ${at}, after the retry: ${JSON.stringify(after)}`);
            return failed;
          });
          expect(wrong).toEqual([]);
        },
        60_000,
      );
    }

    it.each(CUT_KINDS)(
      "does not bring an old plan back when a failed delivery is retried after a newer event ($when, $lasts)",
      async ({ when, lasts }) => {
        const wrong: string[] = [];
        await forEachCut(mode, [], async (stores, at) => {
          const failed = await deliverCut(stores, { at, when, lasts }, "evt_old", BUY_PRO, NOW - 2000);
          await deliver(stores, "evt_new", CANCEL_NOW, NOW - 1000);
          await deliver(stores, "evt_old", BUY_PRO, NOW - 2000);
          const after = await planState(stores);
          if (!same(after, FREE)) wrong.push(`call ${at}: ${JSON.stringify(after)}`);
          return failed;
        });
        expect(wrong).toEqual([]);
      },
      60_000,
    );

    it("ends the same whatever order Paddle delivers the events in", async () => {
      const history = [BUY_PRO, MOVE_TO_TEAM, CANCEL_LATER, CANCEL_NOW].map((change, index) => ({ id: index, change, occurredAt: NOW + index * 1000 }));
      const wrong: string[] = [];
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        for (const length of [2, 3, 4]) {
          const expected = [{ plan: "team", interval: "year", endsLater: false }, { ...PRO, endsLater: true }, FREE][length - 2];
          for (const order of orders(history.slice(0, length))) {
            const name = `${length}_${order.map(({ id }) => id).join("")}`;
            const userId = `usr_${name}`;
            const subject = { ...SUBJECT, subscriptionId: `sub_${name}`, customerId: null };
            await stores.users.create({ id: userId, email: `${name}@example.test`, passwordHash: "x", plan: "free", createdAt: NOW });
            await stores.billingLinks.bind(subject.subscriptionId, userId);
            for (const { id, change, occurredAt } of order) await deliver(stores, `evt_${name}_${id}`, { ...change, userId, subject }, occurredAt);
            const got = await planState(stores, userId);
            if (JSON.stringify(got) !== JSON.stringify(expected)) wrong.push(`${name}: ${JSON.stringify(got)}`);
          }
        }
      });
      expect(wrong).toEqual([]);
    }, 60_000);

    it("reports an event that is older than the last one applied, and does not apply it later either", async () => {
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        expect(await deliver(stores, "evt_new", CANCEL_NOW, NOW)).toBe("applied");
        expect(await deliver(stores, "evt_old", BUY_PRO, NOW - 1)).toBe("outdated");
        expect(await deliver(stores, "evt_old", BUY_PRO, NOW - 1)).toBe("duplicate");
        expect(await planState(stores)).toEqual(FREE);
        expect(await deliver(stores, "evt_back", BUY_PRO, NOW + 1)).toBe("applied");
        expect(await planState(stores)).toEqual(PRO);
      });
    });

    it("applies two events of the same moment in the order they arrive", async () => {
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        expect(await deliver(stores, "evt_1", BUY_PRO, NOW)).toBe("applied");
        expect(await deliver(stores, "evt_2", MOVE_TO_TEAM, NOW)).toBe("applied");
        expect((await planState(stores)).plan).toBe("team");
      });
    });

    it("applies an event that does not say when it happened, and still turns away older ones after it", async () => {
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        await deliver(stores, "evt_1", BUY_PRO, NOW);
        expect(await deliver(stores, "evt_undated", MOVE_TO_TEAM, null)).toBe("applied");
        expect(await deliver(stores, "evt_old", CANCEL_NOW, NOW - 1)).toBe("outdated");
        expect((await planState(stores)).plan).toBe("team");
      });
    });

    it("keeps the newer change when an older and a newer event arrive together", async () => {
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        await Promise.all([deliver(stores, "evt_new", CANCEL_NOW, NOW), deliver(stores, "evt_old", BUY_PRO, NOW - 1)]);
        expect(await planState(stores)).toEqual(FREE);
      });
    });

    it("applies an event once when it arrives several times together", async () => {
      await withBuyer(() => mode.open(TTL, () => NOW), [], async ({ stores }) => {
        const results = await Promise.all(Array.from({ length: 5 }, () => deliver(stores, "evt_1", BUY_PRO)));
        expect(results.filter((result) => result === "applied")).toHaveLength(1);
        expect(results.filter((result) => result === "duplicate")).toHaveLength(4);
        expect(await planState(stores)).toEqual(PRO);
      });
    });

    it.each(CUT_KINDS)(
      "counts a subscription payment and a pack payment once when a delivery fails at any store call ($when, $lasts)",
      async ({ when, lasts }) => {
        const wrong: string[] = [];
        for (const payment of [SUBSCRIPTION_PAYMENT, PACK_PAYMENT]) {
          await forEachCut(mode, [], async (stores, at) => {
            await stores.billingLinks.bind("txn_paid", USER);
            const { failed, purchases, credits } = await payTwice(stores, { at, when, lasts }, payment.body);
            if (purchases !== 1 || credits !== payment.credits) wrong.push(`${payment.name}, call ${at}: ${purchases} purchases, ${credits} credits`);
            return failed;
          });
        }
        expect(wrong).toEqual([]);
      },
      120_000,
    );
  });
}

describe("the Paddle webhook", () => {
  it("reads when each event happened, and answers 200 to one that comes too late", async () => {
    const server = await startTestServer(testConfig(PADDLE_ENV), { now: () => NOW });
    try {
      const { stores } = server.ctx;
      await stores.users.create({ id: USER, email: "buyer@example.test", passwordHash: "x", plan: "free", createdAt: NOW });
      await stores.billingLinks.bind("sub_plan", USER);
      const body = (id: string, type: string, occurredAt: string, status: string): string =>
        JSON.stringify({
          event_id: id,
          event_type: type,
          occurred_at: occurredAt,
          data: { id: "sub_plan", status, custom_data: { user_id: USER }, items: [{ price: { id: "pri_pro" }, quantity: 1 }] },
        });
      const canceled = body("evt_cancel", "subscription.canceled", "2026-12-20T11:00:05.637846Z", "canceled");
      const activated = body("evt_buy", "subscription.activated", "2026-12-20T11:00:01.120000Z", "active");
      const again = body("evt_again", "subscription.activated", "2026-12-20T11:00:09.120000Z", "active");
      expect(await postSigned(server.baseUrl, canceled)).toBe(200);
      expect(await postSigned(server.baseUrl, activated)).toBe(200);
      expect((await stores.users.findById(USER))?.plan).toBe("free");
      expect(await postSigned(server.baseUrl, again)).toBe(200);
      expect((await stores.users.findById(USER))?.plan).toBe("pro");
    } finally {
      await server.close();
    }
  });
});

/** The write itself fails inside the database, after an earlier write of the same change. */
describe.skipIf(!POSTGRES_AVAILABLE)("plan changes when Postgres rejects a write", () => {
  const REJECTED = [
    { table: "users", change: BUY_PRO, from: FREE, before: [], to: PRO },
    { table: "billing_downgrades", change: CANCEL_LATER, from: FREE, before: [], to: { ...PRO, endsLater: true } },
    { table: "billing_downgrades", change: CANCEL_NOW, from: { ...PRO, endsLater: true }, before: [CANCEL_LATER], to: FREE },
  ];
  it.each(REJECTED)("keeps nothing of $change.kind when $table is refused, so the retry applies it", async ({ table, change, from, before, to }) => {
    await withBuyer(() => openPostgresFixture(TTL, () => NOW), before, async ({ stores, pool }) => {
      await pool.query(`
        CREATE FUNCTION reject_write() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'write rejected'; END $$;
        CREATE TRIGGER reject_write BEFORE INSERT OR UPDATE OR DELETE ON ${table} FOR EACH ROW EXECUTE FUNCTION reject_write();`);
      await expect(deliver(stores, "evt_1", change)).rejects.toThrow("write rejected");
      expect(await planState(stores)).toEqual(from);
      expect(await stores.billingEvents.has("evt_1")).toBe(false);

      await pool.query(`DROP TRIGGER reject_write ON ${table}`);
      expect(await deliver(stores, "evt_1", change)).toBe("applied");
      expect(await planState(stores)).toEqual(to);
    });
  });
});

const SECRET = "whsec_test";
const PADDLE_ENV = {
  PADDLE_API_KEY: "test_sdbx_key",
  PADDLE_WEBHOOK_SECRET: SECRET,
  PADDLE_PRICE_IDS: "pro=pri_pro,pack_500=pri_pack500",
};
const PAID = {
  id: "txn_paid",
  status: "completed",
  currency_code: "USD",
  custom_data: { user_id: USER, utm_source: "newsletter" },
  details: { totals: { total: "1699", currency_code: "USD" } },
};
const SUBSCRIPTION_PAYMENT = { name: "subscription", credits: 0, body: paymentBody("pri_pro") };
const PACK_PAYMENT = { name: "pack", credits: 500, body: paymentBody("pri_pack500") };

function paymentBody(priceId: string): string {
  return JSON.stringify({
    event_id: "evt_paid",
    event_type: "transaction.completed",
    data: { ...PAID, items: [{ price: { id: priceId }, quantity: 1 }] },
  });
}

async function postSigned(baseUrl: string, body: string): Promise<number> {
  const ts = Math.floor(NOW / 1000);
  const h1 = createHmac("sha256", SECRET).update(`${ts}:${body}`).digest("hex");
  const response = await fetch(`${baseUrl}/v1/paddle/webhook`, {
    method: "POST",
    headers: { "content-type": "application/json", "paddle-signature": `ts=${ts};h1=${h1}` },
    body,
  });
  await response.arrayBuffer();
  return response.status;
}

/** Sends one payment through the real webhook, cut, and then again as Paddle's retry when the first answer was not 200. */
async function payTwice(stores: BillingStores, cut: Cut, body: string): Promise<{ failed: boolean; purchases: number; credits: number }> {
  const cutStores = cuttable(stores);
  // The caller closes the stores.
  const server = await startTestServer(testConfig(PADDLE_ENV), { now: () => NOW, stores: { ...(stores as StoreFixture["stores"]), ...cutStores.stores, close: async () => undefined } });
  try {
    cutStores.arm(cut);
    const first = await postSigned(server.baseUrl, body);
    cutStores.arm(null);
    const failed = first !== 200;
    if (failed) expect(await postSigned(server.baseUrl, body)).toBe(200);
    const rows = await stores.conversionEvents.aggregateByAttribution(NOW - DAY, NOW + DAY);
    return {
      failed,
      purchases: rows.reduce((sum, row) => sum + row.purchaseCount, 0),
      credits: (await stores.users.findById(USER))?.bonusCredits ?? -1,
    };
  } finally {
    await server.close();
  }
}
