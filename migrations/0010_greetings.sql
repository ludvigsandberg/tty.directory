-- 0.3.0: greeting previews (the first screen a telnet or tcp app sends, D46) and their
-- history. Captured by the probe at most once a day, read-only: nothing is sent but the
-- telnet negotiation replies MSSP already uses, never credentials.

-- The latest capture, as cells and colours only (`preview.rs`): what the site shows.
CREATE TABLE app_previews (
  app_id     INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,
  body       TEXT    NOT NULL CHECK (length(body) <= 16384),
  updated_at INTEGER NOT NULL
) STRICT;

-- The owner turned capture off: capture stops and the greeting history is deleted.
ALTER TABLE apps ADD COLUMN capture_opt_out INTEGER NOT NULL DEFAULT 0 CHECK (capture_opt_out IN (0, 1));
-- An admin hid the greeting from the site; the data is kept.
ALTER TABLE apps ADD COLUMN preview_hidden INTEGER NOT NULL DEFAULT 0 CHECK (preview_hidden IN (0, 1));
-- When capture was last tried, successful or not: at most once a day.
ALTER TABLE apps ADD COLUMN capture_tried_at INTEGER;

-- Every distinct greeting screen an app has shown. `fingerprint`: SHA-256 of the screen's
-- cells and colours with every run of digits replaced, so counters, clocks and dates don't
-- make new versions. `content`: the screen as ANSI (re-emitted from the sanitized cells),
-- zstd-compressed; the most recent capture with this fingerprint. Kept forever, deleted
-- with the listing or when the owner opts out of capture.
CREATE TABLE greeting_versions (
  id          INTEGER PRIMARY KEY,
  app_id      INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  fingerprint BLOB    NOT NULL CHECK (length(fingerprint) = 32),
  content     BLOB    NOT NULL CHECK (length(content) <= 32768),
  first_seen  INTEGER NOT NULL,
  last_seen   INTEGER NOT NULL,
  times_seen  INTEGER NOT NULL CHECK (times_seen > 0),
  UNIQUE (app_id, fingerprint)
) STRICT;

-- When the greeting changed to a version: appended only for a confirmed change (the new
-- fingerprint in two consecutive successful captures), and not while the app rotates its
-- banner.
CREATE TABLE greeting_changes (
  id         INTEGER PRIMARY KEY,
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  at         INTEGER NOT NULL,
  version_id INTEGER NOT NULL REFERENCES greeting_versions(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX greeting_changes_app_at ON greeting_changes (app_id, at);
CREATE INDEX greeting_changes_version ON greeting_changes (version_id);

-- Per-app bookkeeping for the above: the current version, a capture waiting for its
-- confirmation, the last 10 fingerprints (16 hex digits each, oldest first) and whether
-- the app rotates its banner.
CREATE TABLE greeting_state (
  app_id          INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,
  current_version INTEGER REFERENCES greeting_versions(id) ON DELETE SET NULL,
  pending_fp      BLOB,
  pending_content BLOB,
  pending_at      INTEGER,
  recent          TEXT    NOT NULL DEFAULT '',
  rotating        INTEGER NOT NULL DEFAULT 0 CHECK (rotating IN (0, 1))
) STRICT;
