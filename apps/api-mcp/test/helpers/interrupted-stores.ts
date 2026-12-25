import type { Stores } from "../../src/stores.js";

/** The stores one Paddle delivery writes to. */
export type BillingStores = Pick<Stores, "users" | "billingEvents" | "billingLinks" | "userAttribution" | "conversionEvents">;

export interface Cut {
  /** Which store call fails, counted from 0 across all stores. */
  readonly at: number;
  /** `before`: the call never reached the store. `after`: it took effect, and only the answer was lost. */
  readonly when: "before" | "after";
  /** `once`: only that call fails. `onwards`: every later call fails too, as when the process is killed. */
  readonly lasts: "once" | "onwards";
}

export const CUT_KINDS: readonly Omit<Cut, "at">[] = [
  { when: "before", lasts: "once" },
  { when: "after", lasts: "once" },
  { when: "before", lasts: "onwards" },
  { when: "after", lasts: "onwards" },
];

export class CutError extends Error {}

export interface CuttableStores {
  readonly stores: BillingStores;
  /** Counts store calls from 0 again, and fails the ones `cut` names. Null lets every call through. */
  arm(cut: Cut | null): void;
}

/** The same stores, with the calls named by the armed cut failing. */
export function cuttable(stores: BillingStores): CuttableStores {
  let cut: Cut | null = null;
  let calls = 0;
  const wrap = <T extends object>(store: T): T =>
    new Proxy(store, {
      get(target, property) {
        const member: unknown = Reflect.get(target, property, target);
        if (typeof member !== "function") return member;
        return async (...args: unknown[]): Promise<unknown> => {
          if (cut === null) return Reflect.apply(member, target, args);
          const call = calls++;
          if (call > cut.at && cut.lasts === "onwards") throw new CutError("connection lost");
          if (call !== cut.at) return Reflect.apply(member, target, args);
          if (cut.when === "after") await Reflect.apply(member, target, args);
          throw new CutError("connection lost");
        };
      },
    });
  return {
    stores: {
      users: wrap(stores.users),
      billingEvents: wrap(stores.billingEvents),
      billingLinks: wrap(stores.billingLinks),
      userAttribution: wrap(stores.userAttribution),
      conversionEvents: wrap(stores.conversionEvents),
    },
    arm: (next) => {
      cut = next;
      calls = 0;
    },
  };
}

export function interrupted(stores: BillingStores, cut: Cut): BillingStores {
  const cutStores = cuttable(stores);
  cutStores.arm(cut);
  return cutStores.stores;
}
