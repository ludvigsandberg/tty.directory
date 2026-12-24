-- 0.3.0: daily history is kept forever (as long as the listing exists).
--
-- daily_uptime is no longer pruned (it was kept 400 days), and player counts get a daily
-- table of their own: one row per app per UTC day with the number of samples, their sum
-- (so averages over weeks or months are exact: sum / samples, never an average of
-- averages), the minimum and the maximum. Both tables are rebuilt from the raw rows
-- (checks, player_samples), which are kept 7 days, and only for days whose raw rows are
-- all still there (db::probe::aggregate_daily). Deleting the listing deletes its history.

CREATE TABLE players_daily (
  app_id      INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  day         TEXT    NOT NULL,  -- YYYY-MM-DD UTC
  samples     INTEGER NOT NULL CHECK (samples > 0),
  players_sum INTEGER NOT NULL,
  players_min INTEGER NOT NULL,
  players_max INTEGER NOT NULL,
  PRIMARY KEY (app_id, day)
) STRICT, WITHOUT ROWID;

-- Backfill from the samples that exist now (the last 48 hours under the old retention:
-- the oldest of those days is partial, which is all there is).
INSERT INTO players_daily (app_id, day, samples, players_sum, players_min, players_max)
SELECT app_id, strftime('%Y-%m-%d', sampled_at, 'unixepoch'), COUNT(*), SUM(players),
       MIN(players), MAX(players)
FROM player_samples
GROUP BY app_id, strftime('%Y-%m-%d', sampled_at, 'unixepoch');
