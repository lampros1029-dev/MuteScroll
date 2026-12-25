import { describe, expect, it } from "vitest";

import { applySubscriptionChange, type ApplyResult } from "../../src/billing/apply-subscription.js";
import type { PaddleSubject, SubscriptionChange } from "../../src/billing/provider.js";
import type { Stores } from "../../src/stores.js";
import { openPostgresFixture, POSTGRES_AVAILABLE, STORE_MODES } from "../helpers/postgres.js";

const TTL = { activeMs: 60_000, succeededMs: 60_000, accountSucceededMs: 120_000, failedMs: 60_000 };
const NOW = Date.UTC(2026, 11, 20, 12);
const USER = "usr_buyer";
const SUBJECT: PaddleSubject = { subscriptionId: "sub_seat", customerId: null, transactionId: "txn_pack", checkoutNonce: null };

const PACK: SubscriptionChange = { kind: "grant_pack", userId: USER, credits: 500, grantKey: "txn_pack", subject: SUBJECT };
const ADD_SEAT: SubscriptionChange = { kind: "add_seat", userId: USER, grantKey: "sub_seat", subject: SUBJECT };
const REMOVE_SEAT: SubscriptionChange = { kind: "remove_seat", userId: USER, grantKey: "sub_seat", subject: SUBJECT };

type BillingStores = Pick<Stores, "users" | "billingEvents" | "billingLinks">;

interface Cut {
  /** Which store call fails, counted from 0 across all stores. */
  readonly at: number;
  /** `before`: the call never reached the store. `after`: it took effect, and only the answer was lost. */
  readonly when: "before" | "after";
  /** `once`: only that call fails. `onwards`: every later call fails too, as when the process is killed. */
  readonly lasts: "once" | "onwards";
}

const CUT_KINDS: readonly Omit<Cut, "at">[] = [
  { when: "before", lasts: "once" },
  { when: "after", lasts: "once" },
  { when: "before", lasts: "onwards" },
  { when: "after", lasts: "onwards" },
];

class CutError extends Error {}

/** The same stores, with the calls named by `cut` failing. */
function interrupted(stores: BillingStores, cut: Cut): BillingStores {
  let calls = 0;
  const wrap = <T extends object>(store: T): T =>
    new Proxy(store, {
      get(target, property) {
        const member: unknown = Reflect.get(target, property, target);
        if (typeof member !== "function") return member;
        return async (...args: unknown[]): Promise<unknown> => {
          const call = calls++;
          if (call > cut.at && cut.lasts === "onwards") throw new CutError("connection lost");
          if (call !== cut.at) return Reflect.apply(member, target, args);
          if (cut.when === "after") await Reflect.apply(member, target, args);
          throw new CutError("connection lost");
        };
      },
    });
  return { users: wrap(stores.users), billingEvents: wrap(stores.billingEvents), billingLinks: wrap(stores.billingLinks) };
}

function deliver(stores: BillingStores, eventId: string, change: SubscriptionChange): Promise<ApplyResult> {
  return applySubscriptionChange(stores.users, stores.billingEvents, stores.billingLinks, eventId, change, NOW);
}

async function addBuyer(stores: BillingStores): Promise<void> {
  await stores.users.create({ id: USER, email: "buyer@example.test", passwordHash: "x", plan: "team", createdAt: NOW });
  await stores.billingLinks.bind("txn_pack", USER);
  await stores.billingLinks.bind("sub_seat", USER);
}

async function balance(stores: BillingStores): Promise<{ credits: number; seats: number }> {
  const user = await stores.users.findById(USER);
  return { credits: user?.bonusCredits ?? -1, seats: user?.extraSeats ?? -1 };
}

const SCENARIOS = [
  { name: "a 500-credit pack", before: [], change: PACK, expected: { credits: 500, seats: 0 } },
  { name: "an extra seat", before: [], change: ADD_SEAT, expected: { credits: 0, seats: 1 } },
  { name: "a cancelled seat", before: [ADD_SEAT], change: REMOVE_SEAT, expected: { credits: 0, seats: 0 } },
] as const;

for (const mode of STORE_MODES) {
  describe(`paid grants (${mode.name} stores)`, () => {
    for (const { name, before, change, expected } of SCENARIOS) {
      it.each(CUT_KINDS)(
        `applies ${name} exactly once when a delivery fails at any store call ($when, $lasts) and Paddle retries`,
        async ({ when, lasts }) => {
          const wrong: string[] = [];
          let completed = false;
          for (let at = 0; !completed; at++) {
            const fixture = await mode.open(TTL, () => NOW);
            try {
              await addBuyer(fixture.stores);
              for (const [index, earlier] of before.entries()) await deliver(fixture.stores, `evt_before_${index}`, earlier);

              const failed = await deliver(interrupted(fixture.stores, { at, when, lasts }), "evt_1", change).then(
                () => false,
                (error: unknown) => {
                  if (!(error instanceof CutError)) throw error;
                  return true;
                },
              );
              completed = !failed;
              await deliver(fixture.stores, "evt_1", change);
              const got = await balance(fixture.stores);
              if (got.credits !== expected.credits || got.seats !== expected.seats) {
                wrong.push(`call ${at}: ${got.credits} credits, ${got.seats} seats`);
              }
            } finally {
              await fixture.close();
            }
          }
          expect(wrong).toEqual([]);
        },
        60_000,
      );
    }

    it("grants a pack once when the same event and a second event for the same transaction arrive together", async () => {
      const fixture = await mode.open(TTL, () => NOW);
      try {
        await addBuyer(fixture.stores);
        const same = await Promise.all(Array.from({ length: 5 }, () => deliver(fixture.stores, "evt_1", PACK)));
        expect(same.filter((result) => result === "applied")).toHaveLength(1);
        await deliver(fixture.stores, "evt_2", PACK);
        expect(await balance(fixture.stores)).toEqual({ credits: 500, seats: 0 });
      } finally {
        await fixture.close();
      }
    });

    it("adds up two different packs, and does not bring a cancelled seat back when its first event is repeated", async () => {
      const fixture = await mode.open(TTL, () => NOW);
      try {
        await addBuyer(fixture.stores);
        await deliver(fixture.stores, "evt_pack_1", PACK);
        await deliver(fixture.stores, "evt_pack_2", { ...PACK, credits: 2000, grantKey: "txn_pack_2" });
        await deliver(fixture.stores, "evt_seat", ADD_SEAT);
        await deliver(fixture.stores, "evt_cancel", REMOVE_SEAT);
        expect(await deliver(fixture.stores, "evt_seat", ADD_SEAT)).toBe("duplicate");
        expect(await balance(fixture.stores)).toEqual({ credits: 2500, seats: 0 });
      } finally {
        await fixture.close();
      }
    });
  });
}

/** The write itself fails inside the database, between the claim and the balance. */
describe.skipIf(!POSTGRES_AVAILABLE)("paid grants when Postgres rejects the balance update", () => {
  for (const { name, before, change, expected } of SCENARIOS) {
    it(`keeps no claim for ${name}, so the retry applies it`, async () => {
      const fixture = await openPostgresFixture(TTL, () => NOW);
      try {
        await addBuyer(fixture.stores);
        for (const [index, earlier] of before.entries()) await deliver(fixture.stores, `evt_before_${index}`, earlier);
        const grants = async () => (await fixture.pool.query("SELECT grant_key, kind FROM billing_grants ORDER BY grant_key")).rows;
        const grantsBefore = await grants();
        const balanceBefore = await balance(fixture.stores);

        await fixture.pool.query(`
          CREATE FUNCTION reject_update() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'update rejected'; END $$;
          CREATE TRIGGER reject_update BEFORE UPDATE ON users FOR EACH ROW EXECUTE FUNCTION reject_update();`);
        await expect(deliver(fixture.stores, "evt_1", change)).rejects.toThrow("update rejected");
        expect(await grants()).toEqual(grantsBefore);
        expect(await balance(fixture.stores)).toEqual(balanceBefore);

        await fixture.pool.query("DROP TRIGGER reject_update ON users");
        expect(await deliver(fixture.stores, "evt_1", change)).toBe("applied");
        expect(await balance(fixture.stores)).toEqual(expected);
      } finally {
        await fixture.close();
      }
    });
  }
});
