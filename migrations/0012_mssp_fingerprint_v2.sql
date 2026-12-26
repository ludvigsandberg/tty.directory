-- 0.3.1: MSSP snapshot fingerprints also leave out every purely numeric value (live world
-- counters such as ROOMS, MOBILES, OBJECTS and game clocks changed on every poll, making a
-- snapshot per poll). Rows written with the 0.3.0 rule (version 1) are fingerprinted again
-- and merged on the next start (`db::identity::rekey_mssp`); SQLite can't hash in SQL.
ALTER TABLE mssp_snapshots ADD COLUMN fp_version INTEGER NOT NULL DEFAULT 1 CHECK (fp_version IN (1, 2));
