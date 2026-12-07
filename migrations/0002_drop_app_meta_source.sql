-- D23: tty.json is removed; app_meta is MSSP-only, so the source column is meaningless.
-- (A column's own CHECK constraint is dropped with it, so DROP COLUMN is allowed here.)
ALTER TABLE app_meta DROP COLUMN source;
