-- Paddle can deliver events out of order, and a failed delivery is retried for about two days. An older event
-- must not undo a newer one. No existing row is changed and every value that was valid stays valid.
--
-- plan_event_at: when the last event that set this account's plan happened at Paddle (its `occurred_at`).
-- Null until the first such event after this migration; a null never turns an event away.
-- seat_ended: the seat subscription was cancelled. Paddle never reinstates a cancelled subscription, so the row
-- stays and a late "seat bought" event for it adds nothing.

ALTER TABLE users
  ADD COLUMN IF NOT EXISTS plan_event_at timestamptz;

ALTER TABLE billing_grants DROP CONSTRAINT IF EXISTS billing_grants_kind_check;
ALTER TABLE billing_grants
  ADD CONSTRAINT billing_grants_kind_check CHECK (kind IN ('pack', 'seat', 'seat_ended'));
