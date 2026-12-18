// Parity harness for tests/client_parity.rs (run by Node; not shipped).
// argv: <page.html> <queries.json>. Reads the server-rendered default page, builds rows from
// the same data attributes the browser uses, applies each query with static/app.js's own
// core, and prints {query: [visible slugs in order]} as JSON.
'use strict';
const fs = require('fs');
const path = require('path');
const api = require(path.resolve(__dirname, '..', '..', 'static', 'app.js'));

const html = fs.readFileSync(process.argv[2], 'utf8');
const queries = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'));

const decode = (s) => s
  .replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"')
  .replace(/&#39;/g, "'").replace(/&amp;/g, '&');

function attrs(tag) {
  const out = {};
  const re = /\sdata-([a-z]+)="([^"]*)"/g;
  let m;
  while ((m = re.exec(tag))) out[m[1]] = decode(m[2]);
  return out;
}

const rows = [];
for (const m of html.matchAll(/<li class="row"[^>]*>/g)) rows.push(api.rowFromData(attrs(m[0])));

function options(name) {
  const sel = html.match(new RegExp('<select name="' + name + '">([\\s\\S]*?)</select>'));
  if (!sel) throw new Error('select ' + name + ' not found');
  return [...sel[1].matchAll(/<option value="([^"]*)"/g)].map((m) => decode(m[1])).filter(Boolean);
}

// Kind values come from the tab links (D24), like in the browser.
const kinds = [...html.matchAll(/<a class="tab"[^>]*data-kind="([^"]*)"/g)].map((m) => decode(m[1])).filter(Boolean);
if (kinds.length < 4) throw new Error('kind tabs not found');
const sorts = html.match(/data-sorts="([^"]*)"/)[1].split(' ');
const allowed = { kind: kinds, protocol: options('protocol'), access: options('access'), status: options('status'), sort: sorts };

// Category pages (D40) come from the tab links' paths, like in the browser.
const paths = {};
for (const m of html.matchAll(/<a class="tab" href="([^"]*)" data-kind="([^"]*)"/g)) {
  const p = decode(m[1]).split('?')[0];
  if (m[2] && p !== '/') paths[m[2]] = p;
}
if (Object.keys(paths).length < 4) throw new Error('category paths not found');
// Every tab and sort link in document order, to recompute their hrefs per query.
const links = [...html.matchAll(/<a class="(tab|sort)" href="[^"]*" data-(?:kind|sort)="([^"]*)"/g)]
  .map((m) => ({ key: m[1] === 'tab' ? 'kind' : 'sort', value: decode(m[2]) }));

const result = {};
for (const q of queries) {
  const p = api.parseParams(q, allowed);
  result[q] = api.apply(rows, p, sorts).filter((x) => x.visible).map((x) => x.row.slug);
  // The links the browser would show for this state (syncControls' withOverride).
  result['links:' + q] = links.map((l) => {
    const o = Object.assign({}, p);
    o[l.key] = l.value;
    if (l.key === 'kind') o.picks = false; // a kind tab leaves Picks (D47), as withOverride
    return api.hrefFor(o, sorts[0], paths);
  });
  // Where this state lives, and that reading that URL back gives the same state.
  const href = api.hrefFor(p, sorts[0], paths);
  const u = new URL(href, 'http://x');
  const back = api.paramsFor(u.pathname, u.search, allowed, paths);
  if (JSON.stringify(back) !== JSON.stringify(p)) {
    throw new Error('round trip failed for ' + q + ': ' + href);
  }
  result['href:' + q] = [href];
}
process.stdout.write(JSON.stringify(result));
