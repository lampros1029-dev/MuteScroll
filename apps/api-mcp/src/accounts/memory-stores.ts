import type { MemoryPackCredits } from "../billing/memory-credit-ledger.js";
import {
  EmailTakenError,
  type ApiKeyRecord,
  type ApiKeyStore,
  type GrantKind,
  type NewUser,
  type SessionRecord,
  type SessionStore,
  type UserRecord,
  type UserStore,
} from "./types.js";
import type { PlanUpdate } from "../billing/event-log.js";

/** Single-process account stores. Used when DATABASE_URL is unset; state is lost on restart. */
export class MemoryUserStore implements UserStore, MemoryPackCredits {
  private readonly byId = new Map<string, UserRecord>();
  private readonly idByEmail = new Map<string, string>();
  private readonly grants = new Map<string, { readonly userId: string; readonly kind: GrantKind }>();

  async create(input: NewUser): Promise<UserRecord> {
    if (this.idByEmail.has(input.email)) throw new EmailTakenError();
    const user: UserRecord = {
      ...input,
      emailVerifiedAt: input.emailVerifiedAt ?? null,
      bonusCredits: input.bonusCredits ?? 0,
      extraSeats: input.extraSeats ?? 0,
      billingInterval: input.billingInterval ?? null,
      // Set after the spread, so an input object that carries a field at runtime cannot turn it on.
      isOperator: false,
      promoUnlimited: false,
    };
    this.byId.set(user.id, user);
    this.idByEmail.set(user.email, user.id);
    return { ...user };
  }

  /**
   * Stands in for the manual `UPDATE users SET is_operator = ...` on the Postgres store. It is not part
   * of `UserStore`, so application code, which only sees that interface, cannot call it.
   */
  markOperator(id: string, isOperator: boolean): boolean {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, isOperator });
    return true;
  }

  /** For `MemoryPromoStore`, which shares this process's rows. Undefined when the account does not exist. */
  promoUnlimited(id: string): boolean | undefined {
    return this.byId.get(id)?.promoUnlimited;
  }

  /** Also stands in for the manual SQL that withdraws a promo code. Not part of `UserStore`. */
  markPromoUnlimited(id: string, promoUnlimited: boolean): boolean {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, promoUnlimited });
    return true;
  }

  async findByEmail(email: string): Promise<UserRecord | undefined> {
    const id = this.idByEmail.get(email);
    return id === undefined ? undefined : this.findById(id);
  }

  async findById(id: string): Promise<UserRecord | undefined> {
    const user = this.byId.get(id);
    return user === undefined ? undefined : { ...user };
  }

  /** For `MemoryBillingEventLog`, which changes these rows and its own in one step. Not part of `UserStore`. */
  updatePlan(id: string, update: Pick<PlanUpdate, "plan" | "interval">): void {
    const user = this.byId.get(id);
    if (user === undefined) return;
    this.byId.set(id, {
      ...user,
      plan: update.plan ?? user.plan,
      billingInterval: update.interval === undefined ? user.billingInterval : update.interval,
    });
  }

  async setPlan(id: string, plan: UserRecord["plan"]): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, plan });
    return true;
  }

  async setBillingInterval(id: string, interval: UserRecord["billingInterval"]): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, billingInterval: interval });
    return true;
  }

  async setPassword(id: string, passwordHash: string): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, passwordHash });
    return true;
  }

  async markEmailVerified(id: string, verifiedAt: number): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, emailVerifiedAt: verifiedAt });
    return true;
  }

  async delete(id: string): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.delete(id);
    this.idByEmail.delete(user.email);
    for (const [key, grant] of this.grants) {
      if (grant.userId === id) this.grants.delete(key);
    }
    return true;
  }

  async addBonusCredits(id: string, credits: number): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined || credits <= 0) return false;
    this.byId.set(id, { ...user, bonusCredits: user.bonusCredits + credits });
    return true;
  }

  packCredits(id: string): number {
    return this.byId.get(id)?.bonusCredits ?? 0;
  }

  takePackCredits(id: string, credits: number): void {
    const user = this.byId.get(id);
    if (user !== undefined) this.byId.set(id, { ...user, bonusCredits: user.bonusCredits - credits });
  }

  async addExtraSeat(id: string): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, extraSeats: user.extraSeats + 1 });
    return true;
  }

  async removeExtraSeat(id: string): Promise<boolean> {
    const user = this.byId.get(id);
    if (user === undefined) return false;
    this.byId.set(id, { ...user, extraSeats: Math.max(0, user.extraSeats - 1) });
    return true;
  }

  // The grant methods do no I/O between their two writes, so each one is a single step.
  async grantPack(key: string, userId: string, credits: number, _now: number): Promise<boolean> {
    const user = this.byId.get(userId);
    if (key.length === 0 || this.grants.has(key) || user === undefined || credits <= 0) return false;
    this.grants.set(key, { userId, kind: "pack" });
    this.byId.set(userId, { ...user, bonusCredits: user.bonusCredits + credits });
    return true;
  }

  async grantSeat(key: string, userId: string, _now: number): Promise<boolean> {
    const user = this.byId.get(userId);
    if (key.length === 0 || this.grants.has(key) || user === undefined) return false;
    this.grants.set(key, { userId, kind: "seat" });
    this.byId.set(userId, { ...user, extraSeats: user.extraSeats + 1 });
    return true;
  }

  async revokeSeat(key: string, userId: string, _now: number): Promise<boolean> {
    const user = this.byId.get(userId);
    const grant = this.grants.get(key);
    if (user === undefined || key.length === 0) return false;
    if (grant === undefined) this.grants.set(key, { userId, kind: "seat_ended" });
    if (grant?.kind !== "seat" || grant.userId !== userId) return false;
    this.grants.set(key, { userId, kind: "seat_ended" });
    this.byId.set(userId, { ...user, extraSeats: Math.max(0, user.extraSeats - 1) });
    return true;
  }
}

export class MemorySessionStore implements SessionStore {
  private readonly sessions = new Map<string, SessionRecord>();

  async create(record: SessionRecord): Promise<void> {
    this.sessions.set(record.tokenHash, { ...record });
  }

  async find(tokenHash: string): Promise<SessionRecord | undefined> {
    const record = this.sessions.get(tokenHash);
    return record === undefined ? undefined : { ...record };
  }

  async extend(tokenHash: string, lastSeenAt: number, expiresAt: number): Promise<void> {
    const record = this.sessions.get(tokenHash);
    if (record !== undefined) this.sessions.set(tokenHash, { ...record, lastSeenAt, expiresAt });
  }

  async remove(tokenHash: string): Promise<void> {
    this.sessions.delete(tokenHash);
  }

  async removeForUser(userId: string): Promise<void> {
    for (const [tokenHash, record] of this.sessions) {
      if (record.userId === userId) this.sessions.delete(tokenHash);
    }
  }

  async removeExpired(now: number): Promise<number> {
    let removed = 0;
    for (const [tokenHash, record] of [...this.sessions.entries()]) {
      if (record.expiresAt <= now) {
        this.sessions.delete(tokenHash);
        removed += 1;
      }
    }
    return removed;
  }
}

export class MemoryApiKeyStore implements ApiKeyStore {
  private readonly keys = new Map<string, ApiKeyRecord>();

  async create(record: ApiKeyRecord): Promise<void> {
    this.keys.set(record.id, { ...record });
  }

  async findByHash(keyHash: string): Promise<ApiKeyRecord | undefined> {
    for (const record of this.keys.values()) {
      if (record.keyHash === keyHash) return { ...record };
    }
    return undefined;
  }

  async listForUser(userId: string): Promise<ApiKeyRecord[]> {
    return [...this.keys.values()]
      .filter((record) => record.userId === userId)
      .sort((a, b) => a.createdAt - b.createdAt)
      .map((record) => ({ ...record }));
  }

  async markUsed(id: string, usedAt: number): Promise<void> {
    const record = this.keys.get(id);
    if (record !== undefined) this.keys.set(id, { ...record, lastUsedAt: usedAt });
  }

  async remove(userId: string, id: string): Promise<boolean> {
    const record = this.keys.get(id);
    if (record === undefined || record.userId !== userId) return false;
    this.keys.delete(id);
    return true;
  }

  async removeForUser(userId: string): Promise<void> {
    for (const [id, record] of this.keys) {
      if (record.userId === userId) this.keys.delete(id);
    }
  }
}
