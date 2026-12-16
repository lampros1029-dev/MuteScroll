/** Promo codes. Each half is off when its code is unset. The codes are never logged or echoed in an error. */
export interface PromoConfig {
  /** Code that gives an account free unlimited use (PROMO_UNLIMITED_CODE). Secret. */
  readonly unlimitedCode: string | undefined;
  /** Accounts that may hold the unlimited code (PROMO_UNLIMITED_MAX_ACCOUNTS). */
  readonly unlimitedMaxAccounts: number;
  /** Founding Pass code and its Paddle discount. Set together or not at all. */
  readonly founding: FoundingPromo | undefined;
  /** Codes one account, or one client IP, may try per 15 minutes (PROMO_ATTEMPTS_PER_15_MINUTES). */
  readonly attemptsPerWindow: number;
}

export interface FoundingPromo {
  readonly code: string;
  /** Paddle discount that takes Pro yearly to the Founding Pass price. Paddle counts its uses. */
  readonly discountId: string;
}

export const PROMO_CODE_MAX_CHARS = 64;
/** A shorter unlimited code could be guessed inside the attempt limit. */
const UNLIMITED_CODE_MIN_CHARS = 8;

/** Codes are typed by hand: surrounding space and letter case do not matter. Symbols are kept. */
export function normalizePromoCode(code: string): string {
  return code.trim().toLowerCase();
}

export function readPromoCodes(env: NodeJS.ProcessEnv):
  | { readonly ok: true; readonly unlimitedCode: string | undefined; readonly founding: FoundingPromo | undefined }
  | { readonly ok: false; readonly message: string } {
  const unlimitedCode = nonEmpty(env["PROMO_UNLIMITED_CODE"]);
  const foundingCode = nonEmpty(env["PROMO_FOUNDING_CODE"]);
  const discountId = nonEmpty(env["PROMO_FOUNDING_DISCOUNT_ID"]);
  if (unlimitedCode !== undefined && (unlimitedCode.length < UNLIMITED_CODE_MIN_CHARS || unlimitedCode.length > PROMO_CODE_MAX_CHARS)) {
    return { ok: false, message: `PROMO_UNLIMITED_CODE must be between ${UNLIMITED_CODE_MIN_CHARS} and ${PROMO_CODE_MAX_CHARS} characters` };
  }
  if (foundingCode !== undefined && foundingCode.length > PROMO_CODE_MAX_CHARS) {
    return { ok: false, message: `PROMO_FOUNDING_CODE must be at most ${PROMO_CODE_MAX_CHARS} characters` };
  }
  if (discountId !== undefined && !/^dsc_[A-Za-z0-9]{1,60}$/.test(discountId)) {
    return { ok: false, message: "PROMO_FOUNDING_DISCOUNT_ID must be a Paddle discount id (dsc_...)" };
  }
  if ((foundingCode === undefined) !== (discountId === undefined)) {
    return { ok: false, message: "PROMO_FOUNDING_CODE and PROMO_FOUNDING_DISCOUNT_ID must be set together" };
  }
  if (unlimitedCode !== undefined && foundingCode !== undefined && normalizePromoCode(unlimitedCode) === normalizePromoCode(foundingCode)) {
    return { ok: false, message: "PROMO_UNLIMITED_CODE and PROMO_FOUNDING_CODE must be different codes" };
  }
  return {
    ok: true,
    unlimitedCode,
    founding: foundingCode === undefined || discountId === undefined ? undefined : { code: foundingCode, discountId },
  };
}

function nonEmpty(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed === undefined || trimmed === "" ? undefined : trimmed;
}
