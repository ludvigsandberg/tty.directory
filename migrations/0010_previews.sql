-- D46: text previews. What an app's first screen looks like, as cells and colours only
-- (`preview.rs`): a capture taken by the probe at most once a day, or a preview the owner
-- pasted, which is shown instead. Only the latest capture is kept.

CREATE TABLE app_previews (
  app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  kind       TEXT    NOT NULL CHECK (kind IN ('capture', 'owner')),
  body       TEXT    NOT NULL CHECK (length(body) <= 16384),
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (app_id, kind)
) STRICT, WITHOUT ROWID;

-- The owner turned capture off (the stored capture is deleted with it).
ALTER TABLE apps ADD COLUMN capture_opt_out INTEGER NOT NULL DEFAULT 0 CHECK (capture_opt_out IN (0, 1));
-- An admin hid the preview (capture and owner's alike).
ALTER TABLE apps ADD COLUMN preview_hidden INTEGER NOT NULL DEFAULT 0 CHECK (preview_hidden IN (0, 1));
-- When capture was last tried, successful or not: at most once a day.
ALTER TABLE apps ADD COLUMN capture_tried_at INTEGER;
