import { afterEach, describe, expect, it } from "vitest";

import type { Caller } from "../../src/caller.js";
import type { Hold } from "../../src/billing/billing.js";
import { periodKey } from "../../src/billing/period.js";
import { planDefinition, type PlanId } from "../../src/billing/plans.js";
import { createContext, type AppContext } from "../../src/context.js";
import { FakeWorker } from "../helpers/fake-worker.js";
import { testConfig } from "../helpers/harness.js";
import { STORE_MODES, type StoreFixture } from "../helpers/postgres.js";

const OCT_31 = Date.UTC(2026, 9, 31, 12);
const DAY = 86_400_000;
const FREE = planDefinition("free").monthlyCredits;
const CREATOR = planDefinition("creator").monthlyCredits;

/** Plan credits are spent first, then pack credits, and each credit is spent exactly once. */
describe.each(STORE_MODES)("pack credits ($name)", (mode) => {
  const opened: StoreFixture[] = [];
  afterEach(async () => {
    for (const fixture of opened.splice(0)) await fixture.close();
  });

  async function setup(pack: number) {
    let clock = OCT_31;
    const now = (): number => clock;
    const config = testConfig();
    const fixture = await mode.open(config.jobTtl, now);
    opened.push(fixture);
    const ctx: AppContext = createContext(config, { stores: fixture.stores, worker: new FakeWorker(), now });
    const { users, ledger } = fixture.stores;
    await users.create({ id: "usr_1", email: "pack@example.test", passwordHash: "x", plan: "free", createdAt: clock });
    if (pack > 0) await users.addBonusCredits("usr_1", pack);

    const caller = (plan: PlanId = "free"): Caller => ({ kind: "account", userId: "usr_1", plan, operator: false, unlimited: false });
    const hold = async (plan?: PlanId): Promise<Hold | null> => {
      const outcome = await ctx.billing.hold(caller(plan), "job");
      return outcome.ok ? outcome.hold : null;
    };
    const run = async (credits: number, plan?: PlanId): Promise<boolean> => {
      const held = await hold(plan);
      await held?.settle(credits);
      return held !== null;
    };
    /** One-credit runs until one is refused. */
    const runsLeft = async (plan?: PlanId): Promise<number> => {
      let runs = 0;
      while (await run(1, plan)) runs += 1;
      return runs;
    };
    return {
      ledger, users, hold, run, runsLeft,
      billing: ctx.billing,
      shown: (plan?: PlanId) => ctx.billing.remaining(caller(plan)),
      packLeft: async () => (await users.findById("usr_1"))?.bonusCredits,
      advance: (ms: number) => void (clock += ms),
    };
  }

  it("allows exactly the credits it shows, down to the last pack credit", async () => {
    const { run, shown, packLeft } = await setup(10);
    for (let left = FREE + 10; left > 0; left -= 1) {
      expect(await shown()).toBe(left);
      expect(await run(1), `a run with ${left} credits shown`).toBe(true);
    }
    expect(await shown()).toBe(0);
    expect(await packLeft()).toBe(0);
    expect(await run(1)).toBe(false);
  });

  it("takes the last plan credits and only the rest from the pack", async () => {
    const { run, shown, packLeft } = await setup(10);
    await run(FREE - 1);
    await run(3);
    expect(await packLeft()).toBe(8);
    expect(await shown()).toBe(8);
  });

  it("never charges more than the plan and the pack hold", async () => {
    const { run, shown, packLeft } = await setup(2);
    await run(FREE - 1);
    await run(18);
    expect(await packLeft()).toBe(0);
    expect(await shown()).toBe(0);
  });

  it("counts open runs against the pack, in the figure shown too", async () => {
    const { run, hold, shown, packLeft } = await setup(3);
    await run(FREE);
    const holds = (await Promise.all(Array.from({ length: 10 }, () => hold()))).filter((held) => held !== null);
    expect(holds).toHaveLength(3);
    expect(await shown()).toBe(0);
    await Promise.all(holds.map((held, index) => held.settle(index === 0 ? 0 : 1)));
    expect(await packLeft()).toBe(1);
    expect(await shown()).toBe(1);
  });

  it("keeps a long run from spending a credit another open run holds", async () => {
    const { run, hold, shown } = await setup(2);
    await run(FREE);
    const [long, other] = [await hold(), await hold()];
    await long?.settle(18);
    await other?.settle(1);
    expect(await shown()).toBe(0);
    expect(await run(1)).toBe(false);
  });

  it("does not touch the pack while a plan credit is left, with runs ending together", async () => {
    const { run, hold, packLeft, shown } = await setup(5);
    await run(FREE - 1);
    const holds = await Promise.all([hold(), hold()]);
    await Promise.all(holds.map((held) => held?.settle(1)));
    expect(await packLeft()).toBe(4);
    expect(await shown()).toBe(4);
  });

  it("does not lend credits while runs start and end at once", async () => {
    const { hold, packLeft, shown, runsLeft } = await setup(12);
    let spent = 0;
    const lane = async (): Promise<void> => {
      for (let held = await hold(); held !== null; held = await hold()) {
        await held.settle(1);
        spent += 1;
      }
    };
    await Promise.all(Array.from({ length: 6 }, lane));
    // A lane stops early when the others hold the last credits, so finish them one by one.
    expect(spent + (await runsLeft())).toBe(FREE + 12);
    expect(await packLeft()).toBe(0);
    expect(await shown()).toBe(0);
  });

  it("takes pack credits once when a run is settled again", async () => {
    const { run, hold, packLeft, shown } = await setup(5);
    await run(FREE);
    const held = await hold();
    await held?.settle(2);
    await held?.settle(2);
    expect(await packLeft()).toBe(3);
    expect(await shown()).toBe(3);
  });

  it("takes pack credits once when the hold had already been given back", async () => {
    const { run, hold, ledger, packLeft, shown, advance } = await setup(5);
    await run(FREE);
    const held = await hold();
    advance(1000);
    expect(await ledger.releaseStaleHolds(OCT_31, OCT_31 + 1000)).toBe(1);
    await held?.settle(2);
    await held?.settle(2);
    expect(await packLeft()).toBe(3);
    expect(await shown()).toBe(3);
  });

  it("keeps unspent pack credits into the next month, and gives the plan's credits again", async () => {
    const { run, runsLeft, shown, advance } = await setup(10);
    await run(FREE + 4);
    expect(await shown()).toBe(6);
    advance(DAY);
    expect(await shown()).toBe(FREE + 6);
    expect(await runsLeft()).toBe(FREE + 6);
    advance(31 * DAY);
    expect(await shown()).toBe(FREE);
  });

  it("charges a run that ends next month to the month it started in", async () => {
    const { run, hold, shown, packLeft, advance } = await setup(5);
    await run(FREE - 1);
    const held = await hold();
    advance(DAY);
    await held?.settle(3);
    expect(await packLeft()).toBe(3);
    expect(await shown()).toBe(FREE + 3);
  });

  it("does not count spent pack credits against a bigger plan bought the same month", async () => {
    const { run, shown } = await setup(10);
    await run(FREE + 10);
    expect(await shown("creator")).toBe(CREATOR - FREE);
  });

  it("lets the pack be used after a move to a smaller plan", async () => {
    const { run, shown, runsLeft } = await setup(10);
    await run(300, "creator");
    expect(await shown()).toBe(10);
    expect(await runsLeft()).toBe(10);
  });

  it("puts right an account whose spent pack credits were already counted as plan use", async () => {
    const { ledger, shown, runsLeft } = await setup(5);
    const run = { userId: "usr_1", jobId: "old", runKey: "old", period: periodKey(OCT_31), now: OCT_31 };
    await ledger.reserve({ ...run, credits: 1, allowance: FREE });
    await ledger.settle({ ...run, reserved: 1, charged: FREE + 5 });
    expect(await shown()).toBe(5);
    expect(await runsLeft()).toBe(5);
  });

  it("spends the team owner's pack for a member, never the member's own", async () => {
    const { users, billing, packLeft } = await setup(4);
    await users.create({ id: "usr_member", email: "member@example.test", passwordHash: "x", plan: "free", createdAt: OCT_31 });
    await users.addBonusCredits("usr_member", 9);
    const member: Caller = { kind: "account", userId: "usr_member", plan: "team", operator: false, unlimited: false, billingUserId: "usr_1" };
    const team = planDefinition("team").monthlyCredits;
    for (const cost of [team, 1, 1]) {
      const outcome = await billing.hold(member, "job");
      if (!outcome.ok) throw new Error("expected a hold");
      await outcome.hold.settle(cost);
    }
    expect(await packLeft()).toBe(2);
    expect(await billing.remaining(member)).toBe(2);
    expect((await users.findById("usr_member"))?.bonusCredits).toBe(9);
  });

  it("does not lose a pack bought while a run is being charged", async () => {
    const { run, hold, users, packLeft } = await setup(3);
    await run(FREE);
    const held = await hold();
    await Promise.all([held?.settle(2), users.addBonusCredits("usr_1", 500), users.addBonusCredits("usr_1", 500)]);
    expect(await packLeft()).toBe(1001);
  });
});
