-- M6 close: a short curator's note for "Start here" (§4, §10, D31). Set with
-- `ttyd feature <slug> <rank> --note "..."`; sanitized, at most 32 characters so it always
-- fits the terminal welcome screen at 80 columns.
ALTER TABLE apps ADD COLUMN featured_note TEXT
  CHECK (featured_note IS NULL OR length(featured_note) BETWEEN 1 AND 32);
