-- 0.3.0: greeting previews (the first screen a telnet or tcp app sends, D46) and their
-- history. Captured by the probe at most once a day, read-only: nothing is sent but the
-- telnet negotiation replies MSSP already uses, never credentials.

-- The latest capture, as cells and colours only (`preview.rs`): what the site shows.
CREATE TABLE app_previews (
  app_id     INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,
  body       TEXT    NOT NULL CHECK (length(body) <= 16384),
  updated_at INTEGER NOT NULL
) STRICT;

-- The owner turned capture off: capture stops and every stored greeting is deleted.
ALTER TABLE apps ADD COLUMN capture_opt_out INTEGER NOT NULL DEFAULT 0 CHECK (capture_opt_out IN (0, 1));
-- An admin hid the greeting from the site; the data is kept.
ALTER TABLE apps ADD COLUMN preview_hidden INTEGER NOT NULL DEFAULT 0 CHECK (preview_hidden IN (0, 1));
-- When capture was last tried, successful or not: at most once a day.
ALTER TABLE apps ADD COLUMN capture_tried_at INTEGER;

-- Every distinct greeting screen an app has shown, at most 50 per app (`db::greeting`).
-- `fingerprint`: SHA-256 of the screen's cells and colours with every number replaced, so
-- counters, clocks and dates don't make new versions. `content`: the screen as ANSI
-- (re-emitted from the sanitized cells), zstd-compressed; the most recent capture with
-- this fingerprint. Kept forever, deleted with the listing or when the owner opts out of
-- capture. Not listed on the site: a dormant listing shows its most recently seen one.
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
-- The dormant page's "most recently seen" lookup.
CREATE INDEX greeting_versions_app_last_seen ON greeting_versions (app_id, last_seen);
