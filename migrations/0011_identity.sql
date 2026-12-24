-- 0.3.0: history kept forever for what probes already see (D48), the directory's own daily
-- figures and the listing change log. Every app-owned row is deleted with the listing.

-- The full MSSP variable set, one row per distinct set. `fingerprint`: SHA-256 of the set
-- without the variables that change on every poll (PLAYERS, UPTIME and anything whose
-- name contains PLAYERS or TIME; `db::identity`). `data`: the full set as first seen, JSON.
CREATE TABLE mssp_snapshots (
  id          INTEGER PRIMARY KEY,
  app_id      INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  fingerprint BLOB    NOT NULL CHECK (length(fingerprint) = 32),
  data        TEXT    NOT NULL CHECK (length(data) <= 65536),
  first_seen  INTEGER NOT NULL,
  last_seen   INTEGER NOT NULL,
  UNIQUE (app_id, fingerprint)
) STRICT;

-- Each distinct boot time an app's MSSP UPTIME reported (unix time). Values within two
-- minutes of the latest are the same boot (servers that compute it from their clock drift).
CREATE TABLE app_reboots (
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  booted_at  INTEGER NOT NULL,
  first_seen INTEGER NOT NULL,
  last_seen  INTEGER NOT NULL,
  PRIMARY KEY (app_id, booted_at)
) STRICT, WITHOUT ROWID;
-- The boot time MSSP reported last, from the first release's data.
INSERT INTO app_reboots (app_id, booted_at, first_seen, last_seen)
  SELECT app_id, reported_uptime, updated_at, updated_at FROM app_meta
  WHERE reported_uptime BETWEEN 946684800 AND updated_at + 300;

-- What an app's protocol says about it, one row per distinct value:
--   ssh_host_key   "<algorithm> SHA256:<base64>" of the key the server proved in key exchange
--   ssh_version    the server's identification line ("SSH-2.0-OpenSSH_9.6")
--   telnet_options the options the server offered (WILL or DO), names sorted ("GMCP,MSSP")
CREATE TABLE app_identity (
  id         INTEGER PRIMARY KEY,
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  kind       TEXT    NOT NULL CHECK (kind IN ('ssh_host_key', 'ssh_version', 'telnet_options')),
  value      TEXT    NOT NULL CHECK (length(value) <= 1024),
  first_seen INTEGER NOT NULL,
  last_seen  INTEGER NOT NULL,
  UNIQUE (app_id, kind, value)
) STRICT;
-- When the SSH identity was last read (at most once a day per app).
ALTER TABLE apps ADD COLUMN identity_tried_at INTEGER;

-- The directory per UTC day. `listings` and `up`: live listings and how many of them were up,
-- as of the day's last hourly run (NULL for days before 0.3.0). `players_avg`: the sum over
-- reporting apps of each app's average that day; `players_peak`: the busiest hour's total.
CREATE TABLE directory_daily (
  day          TEXT    PRIMARY KEY,
  listings     INTEGER,
  up           INTEGER,
  players_avg  REAL,
  players_peak INTEGER
) STRICT, WITHOUT ROWID;

-- Edits to a listing's name, host, port, kind and description: who, when, old and new.
-- Admins only. The editor's account may be deleted later: the row stays, without the user.
CREATE TABLE listing_changes (
  id        INTEGER PRIMARY KEY,
  app_id    INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  at        INTEGER NOT NULL,
  user_id   INTEGER REFERENCES users(id) ON DELETE SET NULL,
  field     TEXT    NOT NULL CHECK (field IN ('name', 'host', 'port', 'kind', 'description')),
  old_value TEXT,
  new_value TEXT
) STRICT;
CREATE INDEX listing_changes_app_at ON listing_changes (app_id, at);
