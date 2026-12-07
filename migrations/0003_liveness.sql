-- M3: liveness bookkeeping.

-- One row per status change, written in the same transaction as the app_status update.
-- Source for "Back up" (§10). Retention: 1 year.
CREATE TABLE status_transitions (
  id          INTEGER PRIMARY KEY,
  app_id      INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  from_status TEXT    NOT NULL CHECK (from_status IN ('up', 'degraded', 'down', 'unknown')),
  to_status   TEXT    NOT NULL CHECK (to_status IN ('up', 'degraded', 'down', 'unknown')),
  at          INTEGER NOT NULL
) STRICT;
CREATE INDEX status_transitions_app_at ON status_transitions (app_id, at);
CREATE INDEX status_transitions_at ON status_transitions (at);

-- Start of the current verification round, so a resubmission's 3 checks are counted
-- separately from older ones (D16).
ALTER TABLE apps ADD COLUMN verify_started_at INTEGER;
UPDATE apps SET verify_started_at = updated_at WHERE state = 'verifying';

-- telnet+tls: certificate problems that don't fail liveness (§6.2).
ALTER TABLE app_status ADD COLUMN tls_note TEXT
  CHECK (tls_note IS NULL OR tls_note IN ('untrusted', 'expired', 'name-mismatch', 'invalid'));
