-- M9.9 (D44): long-term history.
--
-- Retention changes with it (db::probe::retention): player samples, daily uptime and status
-- transitions are kept forever, individual checks for 90 days.

-- Only the retention job used this index, and player samples are no longer deleted. Every
-- other read goes through the primary key (app_id, sampled_at).
DROP INDEX player_samples_time;

-- One app's player figures per UTC day, from player_samples. Recomputed hourly for
-- yesterday and today; missing days are filled in on start. Kept forever.
CREATE TABLE players_daily (
  app_id  INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  day     TEXT    NOT NULL,  -- YYYY-MM-DD UTC
  avg     INTEGER NOT NULL,
  peak    INTEGER NOT NULL,
  min     INTEGER NOT NULL,
  samples INTEGER NOT NULL,
  PRIMARY KEY (app_id, day)
) STRICT, WITHOUT ROWID;

-- Live and up apps, recorded once an hour. They can't be rebuilt later (past app states
-- aren't kept), so /stats history for them starts with this migration. Kept forever.
CREATE TABLE directory_hourly (
  hour       INTEGER PRIMARY KEY,  -- unix seconds, start of the UTC hour
  live_count INTEGER NOT NULL,
  up_count   INTEGER NOT NULL
) STRICT;

-- The directory per UTC day. Online figures come from player_samples (the half-hourly sum
-- of each app's fresh sample) and can be rebuilt; live/up are the day's hourly averages.
-- NULL: nothing to compute from that day. Kept forever.
CREATE TABLE directory_daily (
  day            TEXT    PRIMARY KEY,  -- YYYY-MM-DD UTC
  online_avg     INTEGER,
  online_peak    INTEGER,
  reporting_apps INTEGER,
  live_count     INTEGER,
  up_count       INTEGER
) STRICT, WITHOUT ROWID;
