-- 0.3.7 (D61): aggregated usage counters. Kept forever, like the other daily tables. No
-- IP address is ever stored: unique clients are counted through a salted hash whose salt
-- and hashes exist only for the current UTC day and are deleted when it is over.

-- Sessions to tty.directory's own ssh and telnet interfaces, per UTC day.
CREATE TABLE terminal_daily (
  day            TEXT    PRIMARY KEY,  -- YYYY-MM-DD UTC
  sessions       INTEGER NOT NULL DEFAULT 0,
  ssh            INTEGER NOT NULL DEFAULT 0,
  telnet         INTEGER NOT NULL DEFAULT 0,
  unique_clients INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;

-- Today's salt (random, 32 bytes). Deleted, with today's hashes, once the day is over.
CREATE TABLE usage_salt (
  day  TEXT PRIMARY KEY,
  salt BLOB NOT NULL CHECK (length(salt) = 32)
) STRICT, WITHOUT ROWID;

-- SHA-256(salt || client IP) of today's clients, to count each one once.
CREATE TABLE usage_clients_today (
  day    TEXT NOT NULL,
  client BLOB NOT NULL CHECK (length(client) = 32),
  PRIMARY KEY (day, client)
) STRICT, WITHOUT ROWID;

-- Connect-command copies per listing per UTC day. Nothing per user.
CREATE TABLE copies_daily (
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  day    TEXT    NOT NULL,
  copies INTEGER NOT NULL,
  PRIMARY KEY (app_id, day)
) STRICT, WITHOUT ROWID;
