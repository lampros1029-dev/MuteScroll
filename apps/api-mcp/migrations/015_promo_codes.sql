-- Free unlimited use granted by a promo code (PROMO_UNLIMITED_CODE). No existing row is changed and
-- every value that was valid stays valid. Separate from `users.is_operator`, which stays hand-set, and from `users.plan`,
-- which a promo code never changes.
-- Only a SHA-256 of the normalised code is stored, never the code.
--
-- Withdraw it from everybody (takes effect on each account's next request):
--   UPDATE users SET promo_unlimited = FALSE WHERE promo_unlimited;
-- The redemption rows stay, so a withdrawn account cannot turn it back on with the same code. Unset
-- PROMO_UNLIMITED_CODE as well to stop new accounts from redeeming it.

ALTER TABLE users
  ADD COLUMN IF NOT EXISTS promo_unlimited BOOLEAN NOT NULL DEFAULT FALSE;

-- One row per account and code. Deleting the account frees its place under PROMO_UNLIMITED_MAX_ACCOUNTS.
CREATE TABLE IF NOT EXISTS promo_redemptions (
  code_hash   text NOT NULL CHECK (char_length(code_hash) = 64),
  user_id     text NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  redeemed_at timestamptz NOT NULL,
  PRIMARY KEY (code_hash, user_id)
);
CREATE INDEX IF NOT EXISTS promo_redemptions_user_idx ON promo_redemptions (user_id);

-- Runs of an unlimited account are counted under '<YYYY-MM>:unlimited', apart from the month its plan,
-- team pool and pack credits are checked against.
ALTER TABLE credit_ledger DROP CONSTRAINT IF EXISTS credit_ledger_period_check;
ALTER TABLE credit_ledger
  ADD CONSTRAINT credit_ledger_period_check CHECK (period ~ '^[0-9]{4}-[0-9]{2}(:unlimited)?$');
