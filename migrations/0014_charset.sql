-- 0.3.4: the character set an app's greeting uses when it isn't UTF-8 (`preview::Charset`),
-- as a directory recorded it (mu*index's charset field for the 0.3.2 seed). The server's own
-- MSSP CHARSET, when it reports one, comes first; valid UTF-8 is always read as UTF-8.
-- NULL: unknown (CP437 for anything that isn't UTF-8, the BBS default).
ALTER TABLE apps ADD COLUMN charset TEXT
  CHECK (charset IS NULL OR charset IN ('cp437', 'latin1', 'gbk', 'big5', 'euc-kr'));
