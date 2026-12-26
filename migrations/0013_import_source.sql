-- 0.3.2: where an imported listing came from (`ttyd import`'s optional `source` column):
-- "muindex", "lociterm", or both ("lociterm;muindex"). Shown on the admin app page only.
-- NULL for rows imported before 0.3.2 (the hand-checked launch seed) and for submissions.
ALTER TABLE apps ADD COLUMN import_source TEXT
  CHECK (import_source IS NULL OR (length(import_source) BETWEEN 1 AND 64));
