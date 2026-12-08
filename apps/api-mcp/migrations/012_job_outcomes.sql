-- How many jobs reached each terminal outcome per UTC day. Additive: no existing table changes.
-- Job rows are deleted when they expire, so these counts are kept separately and are never pruned.
-- outcome: 'succeeded' or the worker failure code. client: chatgpt, claude, cursor, web or other.
-- Counts only. This table stores no job ids, account ids, URLs, user agents or IP addresses.

CREATE TABLE IF NOT EXISTS job_outcome_counts (
  day     date    NOT NULL,
  outcome text    NOT NULL CHECK (char_length(outcome) BETWEEN 1 AND 80),
  client  text    NOT NULL CHECK (char_length(client) BETWEEN 1 AND 40),
  count   integer NOT NULL DEFAULT 0 CHECK (count >= 0),
  PRIMARY KEY (day, outcome, client)
);
