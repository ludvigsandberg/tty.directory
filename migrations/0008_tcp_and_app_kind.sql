-- no-transaction
-- M9.6 (D38): protocol `tcp` (connect with `nc host port`) and kind `ssh-app` → `app`.
--
-- SQLite can't change CHECK constraints in place, so `apps` is rebuilt with SQLite's
-- documented procedure (https://www.sqlite.org/lang_altertable.html, "other kinds of
-- table schema changes"): foreign keys off, new table, copy, drop, rename, indexes,
-- foreign_key_check, foreign keys on. It runs outside sqlx's transaction (the first line)
-- because `PRAGMA foreign_keys` can't change inside one; the copy has its own.
-- `ttyd` writes a checked backup before applying any pending migration (M9.6).

PRAGMA foreign_keys = OFF;

BEGIN;

CREATE TABLE apps_new (
  id                INTEGER PRIMARY KEY,
  slug              TEXT    NOT NULL UNIQUE CHECK (length(slug) BETWEEN 1 AND 64),
  name              TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 60),
  tagline           TEXT    CHECK (tagline IS NULL OR length(tagline) <= 80),
  description       TEXT    CHECK (description IS NULL OR length(description) <= 1000),
  kind              TEXT    NOT NULL CHECK (kind IN ('mud', 'bbs', 'app', 'pubnix', 'other')),
  access            TEXT    NOT NULL CHECK (access IN ('open', 'guest', 'registration')),
  protocol          TEXT    NOT NULL CHECK (protocol IN ('ssh', 'telnet', 'telnet+tls', 'tcp')),
  host              TEXT    NOT NULL CHECK (length(host) BETWEEN 1 AND 253 AND host = lower(host)),  -- D17
  port              INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
  ssh_user          TEXT    CHECK (ssh_user IS NULL OR (protocol = 'ssh' AND length(ssh_user) <= 32)),
  homepage_url      TEXT    CHECK (homepage_url IS NULL OR length(homepage_url) <= 300),
  source_url        TEXT    CHECK (source_url IS NULL OR length(source_url) <= 300),
  terminal_notes    TEXT    CHECK (terminal_notes IS NULL OR length(terminal_notes) <= 120),
  uses_key_identity INTEGER NOT NULL DEFAULT 0 CHECK (uses_key_identity IN (0, 1)),
  state             TEXT    NOT NULL CHECK (state IN ('verifying', 'live', 'rejected', 'dormant', 'hidden')),
  state_reason      TEXT,
  featured_rank     INTEGER,
  imported          INTEGER NOT NULL DEFAULT 0 CHECK (imported IN (0, 1)),
  probe_opt_out     INTEGER NOT NULL DEFAULT 0 CHECK (probe_opt_out IN (0, 1)),
  submitted_by      INTEGER REFERENCES users(id) ON DELETE SET NULL,
  owner_id          INTEGER REFERENCES users(id) ON DELETE SET NULL,
  owner_verified_at INTEGER,
  owner_method      TEXT    CHECK (owner_method IS NULL OR owner_method IN ('dns', 'https', 'mssp', 'ssh-banner', 'ssh-ident')),
  created_at        INTEGER NOT NULL,
  live_at           INTEGER,
  updated_at        INTEGER NOT NULL,
  verify_started_at INTEGER,
  featured_note     TEXT    CHECK (featured_note IS NULL OR length(featured_note) BETWEEN 1 AND 32),
  multi_user        INTEGER NOT NULL DEFAULT 1 CHECK (multi_user IN (0, 1)),
  dormant_by_owner  INTEGER NOT NULL DEFAULT 0 CHECK (dormant_by_owner IN (0, 1))
) STRICT;

INSERT INTO apps_new (
  id, slug, name, tagline, description, kind, access, protocol, host, port, ssh_user,
  homepage_url, source_url, terminal_notes, uses_key_identity, state, state_reason,
  featured_rank, imported, probe_opt_out, submitted_by, owner_id, owner_verified_at,
  owner_method, created_at, live_at, updated_at, verify_started_at, featured_note,
  multi_user, dormant_by_owner
)
SELECT
  id, slug, name, tagline, description,
  CASE kind WHEN 'ssh-app' THEN 'app' ELSE kind END,
  access, protocol, host, port, ssh_user,
  homepage_url, source_url, terminal_notes, uses_key_identity, state, state_reason,
  featured_rank, imported, probe_opt_out, submitted_by, owner_id, owner_verified_at,
  owner_method, created_at, live_at, updated_at, verify_started_at, featured_note,
  multi_user, dormant_by_owner
FROM apps;

DROP TABLE apps;
ALTER TABLE apps_new RENAME TO apps;

-- D15: rejected rows never block dedupe.
CREATE UNIQUE INDEX apps_endpoint ON apps (protocol, host, port) WHERE state <> 'rejected';
CREATE INDEX apps_state_live_at ON apps (state, live_at);
CREATE INDEX apps_featured ON apps (featured_rank) WHERE featured_rank IS NOT NULL;
CREATE INDEX apps_submitted_by ON apps (submitted_by);
CREATE INDEX apps_owner_id ON apps (owner_id);

PRAGMA foreign_key_check;

COMMIT;

PRAGMA foreign_keys = ON;
