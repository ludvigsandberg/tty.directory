-- D47: the used size of each stored preview (columns × rows, at most 80 × 25), so the list
-- can tell the hover popup its size before the preview itself is fetched. Written with the
-- body (`Preview::size`); existing bodies are measured here from their JSON
-- (`{"rows":[[[fg,bg,flags,"text"],…],…]}`). This backfill counts trailing spaces as used;
-- the next capture or paste stores the exact size.

ALTER TABLE app_previews ADD COLUMN used_cols INTEGER NOT NULL DEFAULT 80 CHECK (used_cols BETWEEN 1 AND 80);
ALTER TABLE app_previews ADD COLUMN used_rows INTEGER NOT NULL DEFAULT 25 CHECK (used_rows BETWEEN 1 AND 25);

UPDATE app_previews SET
  used_rows = MAX(1, MIN(25, json_array_length(body, '$.rows'))),
  used_cols = MAX(1, MIN(80, COALESCE((
    SELECT MAX(w) FROM (
      SELECT SUM(length(json_extract(s.value, '$[3]'))) AS w
      FROM json_each(app_previews.body, '$.rows') AS r, json_each(r.value) AS s
      GROUP BY r.key
    )
  ), 80)));
