-- The operator's own account. Independent of `users.plan`: it lifts usage limits and is never a subscription.
-- Additive. No application code writes this column; it is set by hand in the database.

ALTER TABLE users
  ADD COLUMN IF NOT EXISTS is_operator BOOLEAN NOT NULL DEFAULT FALSE;
