-- M7 (D33): server-side sessions. The cookie carries a random 256-bit token; only its
-- SHA-256 is stored, so a copy of the database can't be used to log in. Deleting a row
-- logs that session out at once (logout, account deletion; bans in M8).
CREATE TABLE sessions (
  id_hash    TEXT    PRIMARY KEY CHECK (length(id_hash) = 64),  -- hex SHA-256 of the token
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  csrf       TEXT    NOT NULL CHECK (length(csrf) = 64),        -- per-session CSRF token
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX sessions_user ON sessions (user_id);
CREATE INDEX sessions_expires ON sessions (expires_at);
