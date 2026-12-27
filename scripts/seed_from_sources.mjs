// Seed CSV from mu*index and LociTerm (0.3.2; both creators gave permission). Dev tool:
//
//   node scripts/seed_from_sources.mjs <games.json> <telnetsupport.json> <listings.json> <out.csv> [hostnames.csv]
//
// Inputs, all downloaded beforehand (this script makes no network requests):
//   games.json          https://mu-index.com/api/dump/games.json   (CC BY 4.0, mu*index)
//   telnetsupport.json  https://lociterm.com/telnetsupport.json
//   listings.json       https://tty.directory/listings.json       (what we list already)
//   hostnames.csv       optional: researched details for LociTerm servers whose only name
//                       is a hostname (host,port,name,kind,homepage_url,notes). Hostname-only
//                       servers without a row there are left out (reported).
//
// Writes `out.csv` for `ttyd import` (SPEC §17 columns plus `source`) and `out.csv.report.txt`
// (what was merged and skipped, and why), and prints counts. Only facts are taken: name, address, TLS, homepage. Never
// descriptions, taglines or connect screens (SPEC §17). All text is sanitized again by the
// importer.

import { readFileSync, writeFileSync } from 'node:fs';

// OUT: the CSV; its report goes next to it (OUT.report.txt). Nothing else is written.
const [gamesPath, lociPath, oursPath, OUT, hostnamesPath] = process.argv.slice(2);
if (!OUT) {
  console.error('usage: node scripts/seed_from_sources.mjs <games.json> <telnetsupport.json> <listings.json> <out.csv> [hostnames.csv]');
  process.exit(2);
}
const read = (p) => JSON.parse(readFileSync(p, 'utf8'));
const mu = read(gamesPath).games;
const loci = read(lociPath);
const oursRaw = read(oursPath);
const ours = oursRaw.listings ?? oursRaw;

// ---- helpers ------------------------------------------------------------------------

/** "The Forest's Edge MUD" → "forestsedge". For matching only. */
function normName(s) {
  return String(s ?? '')
    .normalize('NFKD')
    .toLowerCase()
    .replace(/[̀-ͯ]/g, '')
    .replace(/^the\s+/, '')
    .replace(/\b(mud|mush|muck|moo|mux|mu\*|bbs|online)\b/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, ''); // letters and digits in any script (Cyrillic, Hangul…)
}

// Codebase defaults that unrelated servers share ("Mygame" is several different games).
const DEFAULT_NAMES = new Set(['mygame', 'mymud', 'newmud', 'yourmud', 'yourgame', 'unnamed', 'test']);

/** No usable name: a hostname or IP, or a codebase default (CoffeeMud makes up
 * "Unnamed_CM_5d8073" and "Your Muds Name986549031"). Such servers are researched. */
const looksLikeHostname = (s) =>
  /^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(String(s).trim()) ||
  /^(unnamed_cm_[0-9a-f]+|your muds? name\s*\d*)$/i.test(String(s).trim()) ||
  DEFAULT_NAMES.has(normName(s));

/** "mud.tempusmud.com" → "tempusmud.com" (last two labels; good enough for matching). */
function baseDomain(h) {
  const parts = String(h).toLowerCase().replace(/\.$/, '').split('.');
  return parts.slice(-2).join('.');
}

/** "aardwolf.org" → "aardwolf"; "game.addictmud.org" → "addictmud". */
function domainWord(h) {
  return baseDomain(h).split('.')[0];
}

/** mu*index's charset field as `apps.charset` (the same names as `preview::Charset`);
 * UTF-8, ASCII and unknown names are null: nothing to record. */
function charsetName(v) {
  const n = String(v ?? '').toLowerCase().replace(/[^a-z0-9]/g, '');
  if (['gbk', 'gb2312', 'gb18030', 'cp936', 'euccn', '936'].includes(n)) return 'gbk';
  if (['big5', 'big5hkscs', 'cp950', '950'].includes(n)) return 'big5';
  if (['euckr', 'ksc5601', 'cp949', 'uhc', '949'].includes(n)) return 'euc-kr';
  if (['iso88591', 'latin1', 'l1', 'windows1252', 'cp1252', 'iso885915', 'latin9'].includes(n)) return 'latin1';
  if (['cp437', 'ibm437', '437', 'pc8'].includes(n)) return 'cp437';
  return null;
}

// A real web address: a host after the scheme (CoffeeMud's unconfigured "http:///" and
// "http://:27744/" aren't).
const okUrl = (u) =>
  typeof u === 'string' && /^https?:\/\/[a-z0-9][a-z0-9.-]*[a-z0-9](:\d+)?(\/[^\s"<>]*)?$/i.test(u.trim()) && u.length <= 300;

function csvCell(v) {
  const s = String(v ?? '');
  return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

// ---- what we list already ----------------------------------------------------------

const taken = { endpoints: new Set(), names: new Set(), domains: new Map() };
for (const l of ours) {
  const host = String(l.host).toLowerCase();
  taken.endpoints.add(`${host}:${l.port}`);
  taken.names.add(normName(l.name));
  taken.domains.set(`${baseDomain(host)}:${l.port}`, l.name);
}

// ---- candidates from both sources ----------------------------------------------------

/** One candidate game: endpoints it was seen at, names, facts. */
const candidates = [];

for (const g of mu) {
  const eps = (g.endpoints ?? [])
    .filter((e) => e.kind === 'telnet' || e.kind === 'tls')
    .map((e) => ({ host: String(e.host).toLowerCase(), port: e.port, tls: e.kind === 'tls' || !!e.tlsMeasured }));
  if (!eps.length) continue;
  const website = g.fields?.website?.value;
  candidates.push({
    source: 'muindex',
    name: g.fields?.name?.value || g.name,
    eps,
    homepage: okUrl(website) ? website.trim() : '',
    charset: charsetName(g.fields?.charset?.value),
    ref: `mu*index ${g.slug}`,
  });
}

for (const s of loci) {
  let u;
  try {
    u = new URL(s.url);
  } catch {
    continue;
  }
  if (u.protocol !== 'telnet:' && u.protocol !== 'telnets:') continue; // WebSocket: out of scope
  const tls = u.protocol === 'telnets:';
  const port = Number(u.port || (tls ? 992 : 23));
  candidates.push({
    source: 'lociterm',
    name: s.host,
    eps: [{ host: u.hostname.toLowerCase(), port, tls }],
    homepage: '',
    ref: `LociTerm ${s.url}`,
  });
}

// ---- merge duplicates across sources -------------------------------------------------
// Same game when: an endpoint is shared, or the same base domain and port, or the same
// normalized name (not for hostname-only names), or a hostname-only name whose domain word
// equals the other's normalized name ("aardwolf.org" ~ "Aardwolf").

const games = [];
const merged = [];
function sameGame(a, b) {
  const an = looksLikeHostname(a.name) ? null : normName(a.name);
  const bn = looksLikeHostname(b.name) ? null : normName(b.name);
  for (const x of a.eps) for (const y of b.eps) {
    if (x.host === y.host && x.port === y.port) return 'same address';
    // Shared hosting (aresmush.com, mud.de, godwars.net…) runs different games on one
    // domain: the same domain and port is the same game only with the same name (or none).
    if (x.port === y.port && baseDomain(x.host) === baseDomain(y.host) && (!an || !bn || an === bn)) {
      return 'same domain and port';
    }
  }
  if (an && bn && an.length >= 3 && an === bn) return 'same name';
  if (!an && bn && a.eps.some((e) => domainWord(e.host) === bn)) return 'hostname matches name';
  if (an && !bn && b.eps.some((e) => domainWord(e.host) === an)) return 'hostname matches name';
  return null;
}
for (const c of candidates) {
  const g = games.find((x) => sameGame(x, c));
  if (!g) {
    games.push({ ...c, sources: new Set([c.source]), refs: [c.ref] });
    continue;
  }
  merged.push(`${c.ref} (${c.name}) → ${g.name}: ${sameGame(g, c)}`);
  for (const e of c.eps) if (!g.eps.some((x) => x.host === e.host && x.port === e.port)) g.eps.push(e);
  g.sources.add(c.source);
  g.refs.push(c.ref);
  // A real name beats a hostname; mu*index facts beat LociTerm's.
  if (looksLikeHostname(g.name) && !looksLikeHostname(c.name)) g.name = c.name;
  if (!g.homepage && c.homepage) g.homepage = c.homepage;
  if (!g.charset && c.charset) g.charset = c.charset;
}

// ---- drop what we list already --------------------------------------------------------

const skipped = [];
const fresh = [];
for (const g of games) {
  const nn = looksLikeHostname(g.name) ? null : normName(g.name);
  let why = null;
  for (const e of g.eps) {
    if (taken.endpoints.has(`${e.host}:${e.port}`)) why = `listed already at ${e.host}:${e.port}`;
    else if (taken.domains.has(`${baseDomain(e.host)}:${e.port}`)) why = `listed already as ${taken.domains.get(`${baseDomain(e.host)}:${e.port}`)}`;
    else if (!nn && taken.names.has(domainWord(e.host))) why = `listed already (name ${domainWord(e.host)})`;
  }
  if (!why && nn && nn.length >= 3 && taken.names.has(nn)) why = 'listed already (same name)';
  if (why) skipped.push(`${g.name}: ${why}`);
  else fresh.push(g);
}

// ---- hostname-only names: researched details, or left out ------------------------------

const researched = new Map();
if (hostnamesPath) {
  const lines = readFileSync(hostnamesPath, 'utf8').split(/\r?\n/).filter((l) => l.trim() && !l.startsWith('#'));
  const header = lines.shift().split(',');
  for (const line of lines) {
    // Simple CSV: quoted cells may contain commas.
    const cells = [...line.matchAll(/("([^"]|"")*"|[^,]*)(,|$)/g)].map((m) => m[1].replace(/^"|"$/g, '').replace(/""/g, '"')).slice(0, header.length);
    const row = Object.fromEntries(header.map((h, i) => [h.trim(), (cells[i] ?? '').trim()]));
    researched.set(`${row.host.toLowerCase()}:${row.port}`, row);
  }
}
const needResearch = [];
const rows = [];
for (const g of fresh) {
  // One address: plain telnet when there is one (any telnet client reaches it); TLS noted.
  const plain = g.eps.find((e) => !e.tls);
  const tls = g.eps.find((e) => e.tls);
  const ep = plain ?? tls;
  let { name, homepage } = g;
  let kind = /\bbbs\b|bbs\./i.test(`${g.name} ${ep.host}`) ? 'bbs' : 'mud';
  let multi = 'yes';
  let notes = plain && tls && tls.host === plain.host ? `TLS on port ${tls.port}` : plain && tls ? `TLS: ${tls.host} ${tls.port}` : '';
  // A research row with kind "skip" drops any address (a duplicate under another name).
  const skip = g.eps.map((e) => researched.get(`${e.host}:${e.port}`)).find((r) => r?.kind === 'skip');
  if (skip && !looksLikeHostname(name)) {
    skipped.push(`${g.name} (${ep.host}:${ep.port}): ${skip.notes || 'skipped after research'}`);
    continue;
  }
  if (looksLikeHostname(name)) {
    const r = g.eps.map((e) => researched.get(`${e.host}:${e.port}`)).find(Boolean);
    if (!r || !r.name || r.kind === 'skip') {
      (r ? skipped : needResearch).push(`${g.name} (${ep.host}:${ep.port})${r ? `: ${r.notes || 'skipped after research'}` : ''}`);
      continue;
    }
    name = r.name;
    kind = r.kind || kind;
    multi = r.multi_user || multi;
    homepage = homepage || (okUrl(r.homepage_url) ? r.homepage_url : '');
  }
  rows.push({
    name: name.trim().slice(0, 60),
    kind,
    protocol: ep.tls ? 'telnet+tls' : 'telnet',
    host: ep.host,
    port: ep.port,
    access: 'open',
    homepage_url: homepage,
    ssh_user: '',
    tags: '',
    multi_user: multi,
    terminal_notes: notes.slice(0, 120),
    source: [...g.sources].sort().join(';'),
    charset: g.charset ?? null,
  });
}
rows.sort((a, b) => a.name.localeCompare(b.name));

const cols = ['name', 'kind', 'protocol', 'host', 'port', 'access', 'homepage_url', 'ssh_user', 'tags', 'multi_user', 'terminal_notes', 'source'];
writeFileSync(OUT, [cols.join(','), ...rows.map((r) => cols.map((c) => csvCell(r[c])).join(','))].join('\n') + '\n');

const by = (k) => rows.reduce((m, r) => ((m[r[k]] = (m[r[k]] || 0) + 1), m), {});
console.log(`candidates: ${candidates.length} (mu*index ${mu.length} games, LociTerm ${loci.length} servers; WebSocket-only left out)`);
console.log(`merged duplicates: ${merged.length}`);
console.log(`listed already: ${skipped.length}`);
console.log(`hostname-only, not yet researched: ${needResearch.length}`);
console.log(`rows written: ${rows.length}  kinds ${JSON.stringify(by('kind'))}  protocols ${JSON.stringify(by('protocol'))}  sources ${JSON.stringify(by('source'))}`);
writeFileSync(`${OUT}.report.txt`, ['# merged', ...merged, '', '# skipped', ...skipped, '', '# hostname-only, needs research', ...needResearch, ''].join('\n'));
console.log(`report: ${OUT}.report.txt`);

// 0.3.4: mu*index's charset for rows already imported (the import CSV has no charset column):
// `sqlite3 ttyd.sqlite < OUT.charsets.sql`. Values are from a fixed list; hosts are quoted.
const q = (s) => `'${String(s).replace(/'/g, "''")}'`;
const withCharset = rows.filter((r) => r.charset);
const sql = [
  '-- mu*index charsets for the seeded listings (scripts/seed_from_sources.mjs).',
  'BEGIN;',
  ...withCharset.map((r) => `UPDATE apps SET charset = ${q(r.charset)} WHERE host = ${q(r.host)} AND port = ${r.port} AND charset IS NULL;`),
  'COMMIT;',
  '',
];
writeFileSync(`${OUT}.charsets.sql`, sql.join('\n'));
console.log(`charsets: ${withCharset.length} rows ${JSON.stringify(by('charset'))} → ${OUT}.charsets.sql`);
