-- Initial schema (SPEC §4, decisions D15, D17, D18, D20).
-- All timestamps are UTC unix seconds. Tables are STRICT so SQLite enforces column types.
-- Value lists in CHECK constraints mirror the enums in src/domain/mod.rs. Tags are NOT
-- checked here: the curated tag list lives in code so it can be extended without a migration.

CREATE TABLE users (
  id                INTEGER PRIMARY KEY,
  github_id         INTEGER NOT NULL UNIQUE,
  github_login      TEXT    NOT NULL,
  avatar_url        TEXT,
  github_created_at INTEGER NOT NULL,
  is_admin          INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1)),
  is_banned         INTEGER NOT NULL DEFAULT 0 CHECK (is_banned IN (0, 1)),  -- D20: the only ban state
  created_at        INTEGER NOT NULL,
  last_login_at     INTEGER
) STRICT;

CREATE TABLE apps (
  id                INTEGER PRIMARY KEY,
  slug              TEXT    NOT NULL UNIQUE CHECK (length(slug) BETWEEN 1 AND 64),
  name              TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 60),
  tagline           TEXT    CHECK (tagline IS NULL OR length(tagline) <= 80),
  description       TEXT    CHECK (description IS NULL OR length(description) <= 1000),
  kind              TEXT    NOT NULL CHECK (kind IN ('mud', 'bbs', 'ssh-app', 'pubnix', 'other')),
  access            TEXT    NOT NULL CHECK (access IN ('open', 'guest', 'registration')),
  protocol          TEXT    NOT NULL CHECK (protocol IN ('ssh', 'telnet', 'telnet+tls')),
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
  updated_at        INTEGER NOT NULL
) STRICT;

-- D15: rejected rows never block dedupe.
CREATE UNIQUE INDEX apps_endpoint ON apps (protocol, host, port) WHERE state <> 'rejected';
CREATE INDEX apps_state_live_at ON apps (state, live_at);
CREATE INDEX apps_featured ON apps (featured_rank) WHERE featured_rank IS NOT NULL;
CREATE INDEX apps_submitted_by ON apps (submitted_by);
CREATE INDEX apps_owner_id ON apps (owner_id);

CREATE TABLE app_tags (
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  tag    TEXT    NOT NULL,
  PRIMARY KEY (app_id, tag)
) STRICT, WITHOUT ROWID;
CREATE INDEX app_tags_tag ON app_tags (tag);

CREATE TABLE likes (
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX likes_app_id ON likes (app_id);

-- Retention: 7 days.
CREATE TABLE checks (
  id         INTEGER PRIMARY KEY,
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  checked_at INTEGER NOT NULL,
  ok         INTEGER NOT NULL CHECK (ok IN (0, 1)),
  latency_ms INTEGER,
  error_kind TEXT    CHECK (error_kind IS NULL OR error_kind IN
               ('timeout', 'refused', 'dns', 'unreachable', 'tls', 'bad_banner', 'blocked_address', 'other'))
) STRICT;
CREATE INDEX checks_app_time ON checks (app_id, checked_at);
CREATE INDEX checks_time ON checks (checked_at);

-- Retention: 400 days.
CREATE TABLE daily_uptime (
  app_id         INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  day            TEXT    NOT NULL,  -- YYYY-MM-DD UTC
  checks_total   INTEGER NOT NULL,
  checks_ok      INTEGER NOT NULL,
  avg_latency_ms INTEGER,
  PRIMARY KEY (app_id, day)
) STRICT, WITHOUT ROWID;

CREATE TABLE app_status (
  app_id               INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,
  status               TEXT    NOT NULL CHECK (status IN ('up', 'degraded', 'down', 'unknown')),
  consecutive_failures INTEGER NOT NULL DEFAULT 0,
  last_checked_at      INTEGER,
  last_ok_at           INTEGER,
  status_since         INTEGER
) STRICT;

-- Probe-reported values only; never copied into apps (D18).
CREATE TABLE app_meta (
  app_id          INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,
  source          TEXT    NOT NULL CHECK (source IN ('mssp', 'tty.json')),
  players         INTEGER,
  reported_name   TEXT,
  reported_uptime INTEGER,
  codebase        TEXT,
  genre           TEXT,
  website         TEXT,
  raw_json        TEXT,
  updated_at      INTEGER NOT NULL
) STRICT;

-- Retention: 48 hours.
CREATE TABLE player_samples (
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  sampled_at INTEGER NOT NULL,
  players    INTEGER NOT NULL,
  PRIMARY KEY (app_id, sampled_at)
) STRICT, WITHOUT ROWID;
CREATE INDEX player_samples_time ON player_samples (sampled_at);

CREATE TABLE claims (
  id                     INTEGER PRIMARY KEY,
  app_id                 INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  user_id                INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  token                  TEXT    NOT NULL UNIQUE,
  created_at             INTEGER NOT NULL,
  expires_at             INTEGER NOT NULL,
  verified_at            INTEGER,
  method                 TEXT    CHECK (method IS NULL OR method IN ('dns', 'https', 'mssp', 'ssh-banner', 'ssh-ident')),
  pending_transfer_until INTEGER
) STRICT;
CREATE INDEX claims_app_user ON claims (app_id, user_id);
CREATE INDEX claims_user ON claims (user_id);

-- Admin actions, ownership changes, bans. Retention: 1 year.
-- detail records slug/login so entries stay readable after SET NULL.
CREATE TABLE audit_log (
  id            INTEGER PRIMARY KEY,
  at            INTEGER NOT NULL,
  actor_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
  action        TEXT    NOT NULL,
  app_id        INTEGER REFERENCES apps(id) ON DELETE SET NULL,
  detail        TEXT
) STRICT;
CREATE INDEX audit_log_at ON audit_log (at);
CREATE INDEX audit_log_app ON audit_log (app_id);
