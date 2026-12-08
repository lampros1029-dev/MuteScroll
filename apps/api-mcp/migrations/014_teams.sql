-- Team seats: members of a Team account, pending invites, and the team a job was paid by.
-- Additive. Nothing existing is dropped or rewritten.
-- A person is a member of at most one team (member_user_id is unique). Membership rows are kept when
-- the owner's plan changes: the application only honours them while the owner is on Team and the
-- member is inside the seat count (earliest joined first).
-- Only the SHA-256 of an invite token is stored. An accepted or revoked invite is deleted.

CREATE TABLE IF NOT EXISTS team_members (
  id             text PRIMARY KEY,
  owner_user_id  text NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  member_user_id text NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
  joined_at      timestamptz NOT NULL,
  CHECK (owner_user_id <> member_user_id)
);
CREATE INDEX IF NOT EXISTS team_members_owner_joined_idx ON team_members (owner_user_id, joined_at, id);

CREATE TABLE IF NOT EXISTS team_invites (
  id            text PRIMARY KEY,
  token_hash    text NOT NULL UNIQUE,
  owner_user_id text NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  email         text NOT NULL CHECK (char_length(email) BETWEEN 3 AND 254),
  created_at    timestamptz NOT NULL,
  expires_at    timestamptz NOT NULL,
  UNIQUE (owner_user_id, email)
);
CREATE INDEX IF NOT EXISTS team_invites_expires_at_idx ON team_invites (expires_at);

-- The team whose credits paid for the job. NULL for every job that was not created inside a team.
ALTER TABLE jobs
  ADD COLUMN IF NOT EXISTS team_owner_id text REFERENCES users (id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS jobs_team_created_idx ON jobs (team_owner_id, created_at DESC) WHERE team_owner_id IS NOT NULL;
