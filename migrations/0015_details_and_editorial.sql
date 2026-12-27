-- 0.3.6: listing details (D56), the language filter (D57), English names and editorial
-- descriptions (D58).

-- What the latest capture's bytes were read as (`preview::Observed`): 'utf-8', or the
-- legacy charset used. NULL: plain ASCII, or captured before 0.3.6.
ALTER TABLE app_previews ADD COLUMN charset TEXT
  CHECK (charset IS NULL OR charset IN ('utf-8', 'cp437', 'latin1', 'gbk', 'big5', 'euc-kr'));
-- Recapture everything at the next MSSP visit (the same connection, no extra one), so the
-- charset is known and undeclared CJK greetings are read with the detector.
UPDATE apps SET capture_tried_at = NULL;

-- MSSP LANGUAGE, normalized (`domain::facts::languages`): names joined by ", ", '' for none
-- reported. NULL: not worked out yet (filled at the next MSSP visit, or on start).
ALTER TABLE app_meta ADD COLUMN language TEXT CHECK (language IS NULL OR length(language) <= 200);

-- An English name for a non-English one (北大侠客行 → Peking University Xiake Xing). Set by
-- the editorial import (`ttyd editorial`); shown after the name and searchable.
ALTER TABLE apps ADD COLUMN name_en TEXT
  CHECK (name_en IS NULL OR (length(name_en) BETWEEN 1 AND 80));

-- Who wrote the description: 'owner' (the submitter or verified owner, through the form)
-- or 'editorial' (written by tty.directory from sources, `ttyd editorial`). An owner's
-- description is never overwritten by the editorial import. NULL: no description.
ALTER TABLE apps ADD COLUMN description_source TEXT
  CHECK (description_source IS NULL OR description_source IN ('owner', 'editorial'));
-- Existing descriptions: a submitter's or owner's, unless the listing was imported (then
-- the directory wrote it) and nobody has edited it through the form since.
UPDATE apps SET description_source = CASE
    WHEN imported = 1 AND NOT EXISTS (SELECT 1 FROM listing_changes c
                                      WHERE c.app_id = apps.id AND c.field = 'description')
    THEN 'editorial' ELSE 'owner' END
  WHERE description IS NOT NULL AND description <> '';
-- An editorial description's sources: URLs, one per line. Admin-only.
ALTER TABLE apps ADD COLUMN description_refs TEXT
  CHECK (description_refs IS NULL OR length(description_refs) <= 4000);
