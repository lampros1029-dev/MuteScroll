-- Read-only audit: paid packs and seats that were recorded but may never have reached the account.
-- Before the fix, `billing_grants` was written first and the balance second, so a failure between the two
-- left a paid pack recorded with no credits. Changes nothing: the transaction is READ ONLY and rolled back.
--
--   psql "$DATABASE_URL" -f scripts/audit-pack-grants.sql

BEGIN TRANSACTION READ ONLY;

-- 1. Packs. The table does not keep the pack size (500 or 2000), so the answer comes in two strengths:
--      missing  balance plus everything the account ever spent is below 500 per pack: credits were lost.
--      check    not provable either way, for example a pack that was spent. Compare with Paddle.
--    Not listed: accounts whose balance is more than all but one of their packs could give, so all arrived.
--    `credits_spent` counts plan credits too, so it is the most a pack can have paid.
WITH packs AS (
  SELECT user_id, count(*) AS packs, array_agg(grant_key ORDER BY created_at) AS transactions, max(created_at) AS last_pack_at
    FROM billing_grants
   WHERE kind = 'pack'
   GROUP BY user_id
), spent AS (
  SELECT user_id, sum(credits) AS credits
    FROM credit_ledger
   WHERE kind = 'charge' AND period NOT LIKE '%:unlimited'
   GROUP BY user_id
)
SELECT CASE WHEN u.bonus_credits + coalesce(s.credits, 0) < 500 * p.packs THEN 'missing' ELSE 'check' END AS verdict,
       p.user_id,
       p.packs,
       u.bonus_credits AS balance,
       coalesce(s.credits, 0) AS credits_spent,
       p.last_pack_at,
       p.transactions
  FROM packs p
  JOIN users u ON u.id = p.user_id
  LEFT JOIN spent s ON s.user_id = p.user_id
 WHERE u.bonus_credits <= 2000 * (p.packs - 1)
 ORDER BY verdict DESC, p.last_pack_at;

-- 2. Seats. The count on the account must equal its seat grants. Fewer: a paid seat is missing.
--    More: a cancelled seat was not taken away.
SELECT u.id AS user_id, u.extra_seats, count(g.grant_key) AS seat_grants
  FROM users u
  LEFT JOIN billing_grants g ON g.user_id = u.id AND g.kind = 'seat'
 GROUP BY u.id, u.extra_seats
HAVING u.extra_seats <> count(g.grant_key)
 ORDER BY u.id;

-- 3. Checkouts with no pack grant at all: the event was recorded, then the process died before the grant.
--    Plan, seat and abandoned checkouts are listed too. Only an id that Paddle shows as a completed pack
--    transaction is a lost pack.
SELECT l.user_id, l.paddle_id
  FROM billing_links l
 WHERE l.paddle_id LIKE 'txn\_%'
   AND NOT EXISTS (SELECT 1 FROM billing_grants g WHERE g.grant_key = l.paddle_id)
 ORDER BY l.user_id, l.paddle_id;

ROLLBACK;
