// Headless browser check for the directory page (dev tool; needs Node 18+ and Edge/Chrome).
//
//   node scripts/browser_check.mjs [base_url] [out_dir]
//
// Screenshots go to out_dir when given, otherwise to a new temp directory (printed at the
// start): dev tools write only where they're told or to their own temp dir.
//
// Uses real device emulation over the DevTools protocol (window-size screenshots can't go
// below ~500px wide). For 375/768/1280 x light/dark it saves a screenshot, checks for
// horizontal overflow, and collects console errors/exceptions/CSP violations. It then runs
// keyboard + filter + copy checks with JS on, and filter/visibility checks with JS off.
// Exits non-zero if any check fails.
import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const BASE = process.argv[2] || 'http://127.0.0.1:8080';
const OUT = process.argv[3] || mkdtempSync(join(tmpdir(), 'ttyd-shots-'));
mkdirSync(OUT, { recursive: true });
console.log(`info screenshots: ${OUT}`);

const browsers = [
  process.env.BROWSER,
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  '/usr/bin/chromium',
  '/usr/bin/google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
].filter(Boolean);
const exe = browsers.find((b) => existsSync(b));
if (!exe) throw new Error('no Edge/Chrome found; set BROWSER=/path/to/browser');

const PORT = 9333;
const profile = mkdtempSync(join(tmpdir(), 'ttyd-check-'));
const proc = spawn(exe, ['--headless=new', '--disable-gpu', '--no-first-run', '--hide-scrollbars',
  `--remote-debugging-port=${PORT}`, `--user-data-dir=${profile}`, 'about:blank'], { stdio: 'ignore' });
// Never leave a headless browser behind, and never hang: the whole run gets 4 minutes.
process.on('exit', () => { try { proc.kill(); } catch {} });
setTimeout(() => { console.log('FAIL whole run exceeded 4 minutes (a step is stuck)'); process.exit(2); }, 240000).unref();

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function json(path) {
  for (let i = 0; i < 100; i++) {
    try { return await (await fetch(`http://127.0.0.1:${PORT}${path}`)).json(); } catch { await sleep(100); }
  }
  throw new Error('browser did not start');
}

const targets = await json('/json/list');
const page = targets.find((t) => t.type === 'page');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener('open', r, { once: true }));

let nextId = 1;
const pending = new Map();
const listeners = [];
ws.addEventListener('message', (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(msg.error.message)); else resolve(msg.result);
  } else if (msg.method) {
    listeners.forEach((l) => l(msg));
  }
});
const send = (method, params = {}) => new Promise((resolve, reject) => {
  const id = nextId++;
  pending.set(id, { resolve, reject });
  ws.send(JSON.stringify({ id, method, params }));
});
const evaluate = async (expr) => {
  const r = await send('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) throw new Error('eval failed: ' + JSON.stringify(r.exceptionDetails));
  return r.result.value;
};

let errors = [];
listeners.push((m) => {
  if (m.method === 'Runtime.exceptionThrown') errors.push('exception: ' + m.params.exceptionDetails.text + ' ' + (m.params.exceptionDetails.exception?.description || ''));
  if (m.method === 'Runtime.consoleAPICalled' && (m.params.type === 'error' || m.params.type === 'warning')) errors.push('console.' + m.params.type + ': ' + m.params.args.map((a) => a.value ?? a.description).join(' '));
  if (m.method === 'Log.entryAdded' && (m.params.entry.level === 'error' || m.params.entry.level === 'warning')) errors.push('log: ' + m.params.entry.text + ' ' + (m.params.entry.url || ''));
});

await send('Page.enable');
// Headless pages can lose "focus" across navigations; clipboard reads need a focused page.
await send('Emulation.setFocusEmulationEnabled', { enabled: true });
await send('Runtime.enable');
await send('Log.enable');

// Navigates and waits for the load event, failing loudly after 15 s instead of hanging.
async function navigateAndWait(url) {
  let l;
  const loaded = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`no load event for ${url} within 15 s`)), 15000);
    l = (m) => { if (m.method === 'Page.loadEventFired') { clearTimeout(timer); resolve(); } };
    listeners.push(l);
  });
  try {
    await send('Page.navigate', { url });
    await loaded;
  } finally {
    listeners.splice(listeners.indexOf(l), 1);
  }
}

async function load(url, { width, height = 900, scheme = 'light', js = true }) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: width < 720 });
  // Phones: touch input, so (hover: none) matches like on a real device.
  await send('Emulation.setTouchEmulationEnabled', { enabled: width < 720, maxTouchPoints: 5 });
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] });
  await send('Emulation.setScriptExecutionDisabled', { value: !js });
  // A URL with a #fragment can be a same-document navigation (no load event), so start
  // from about:blank to force a real page load.
  if (url.includes('#')) await navigateAndWait('about:blank');
  await navigateAndWait(url);
  await evaluate('document.fonts.ready.then(() => true)').catch(() => {});
  await sleep(150);
}

const failures = [];
const check = (ok, what) => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`); if (!ok) failures.push(what); };

// 0.3.9: the header is one row at every width, logged in or out: wordmark left, nav right,
// nothing wrapped, clipped or off screen, and every visible nav item fully inside.
const headerExpr = `(() => {
  const top = document.querySelector('header.top'), wm = top.querySelector('.wordmark'), nav = top.querySelector('.nav');
  const vw = document.documentElement.clientWidth;
  const r = (e) => e.getBoundingClientRect();
  const items = [...nav.children].filter((e) => getComputedStyle(e).display !== 'none' && r(e).width > 0 && !e.classList.contains('sep'));
  const mid = (e) => (r(e).top + r(e).bottom) / 2;
  const clipped = items.filter((e) => e.scrollWidth > e.clientWidth + 1 && !e.classList.contains('me'));
  return {
    vw, height: Math.round(r(top).height),
    oneRow: items.every((e) => Math.abs(mid(e) - mid(wm)) < 6),
    inside: r(wm).left >= 0 && items.every((e) => r(e).right <= vw + 0.5),
    wmLeft: r(wm).right <= r(nav).left + 0.5,
    clipped: clipped.map((e) => e.textContent),
    items: items.map((e) => e.textContent.trim()),
    hscroll: document.documentElement.scrollWidth > vw,
  };
})()`;
const checkHeader = async (tag, want) => {
  const h = await evaluate(headerExpr);
  check(h.oneRow && h.inside && h.wmLeft && h.clipped.length === 0 && !h.hscroll && h.height <= 64,
    `${tag}: header is one row, nothing clipped or off screen (${JSON.stringify(h)})`);
  if (want) check(want(h.items), `${tag}: header items (${h.items.join(' | ')})`);
  return h;
};

// ---- Small phones (320 / 360 px): no overflow, nothing clipped, nothing overlapping ----
// Returns horizontal overflow, elements cut by the viewport edge (not by an ancestor that
// clips on purpose, e.g. ellipsis), and pairs of visible interactive elements whose boxes
// overlap (ancestor/descendant pairs excluded), plus the terminal line's geometry.
const narrowExpr = `(() => {
  const w = document.documentElement.clientWidth;
  const shown = (e) => { const r = e.getBoundingClientRect(); const cs = getComputedStyle(e);
    return r.width > 0 && r.height > 0 && cs.visibility !== 'hidden' && !e.closest('[hidden], .sr'); };
  const ancestorClips = (e) => {
    for (let p = e.parentElement; p && p !== document.body; p = p.parentElement) {
      const cs = getComputedStyle(p); const r = p.getBoundingClientRect();
      if (cs.overflowX !== 'visible' && r.left >= -0.5 && r.right <= w + 0.5) return true;
    }
    return false;
  };
  const name = (e) => e.tagName.toLowerCase() + (e.id ? '#' + e.id : '') + (typeof e.className === 'string' && e.className ? '.' + e.className.trim().split(/\\s+/).join('.') : '')
    + (e.textContent.trim() ? ' "' + e.textContent.trim().slice(0, 24) + '"' : '');
  const clipped = [...document.querySelectorAll('body *')].filter((e) => {
    if (!shown(e)) return false;
    const r = e.getBoundingClientRect();
    return (r.left < -0.5 || r.right > w + 0.5) && !ancestorClips(e);
  }).slice(0, 6).map((e) => { const r = e.getBoundingClientRect(); return name(e) + ' [' + Math.round(r.left) + '..' + Math.round(r.right) + ']'; });
  // The part of an element's box that can actually be seen and tapped: clipped by every
  // ancestor that hides overflow (e.g. a line-clamped "New this week").
  // Per line fragment (getClientRects): a link that wraps has two boxes, not their union.
  const visibleRects = (e) => [...e.getClientRects()].map((r) => {
    let left = r.left, top = r.top, right = r.right, bottom = r.bottom;
    for (let p = e.parentElement; p && p !== document.body; p = p.parentElement) {
      const cs = getComputedStyle(p);
      if (cs.overflowX !== 'visible' || cs.overflowY !== 'visible') {
        const q = p.getBoundingClientRect();
        left = Math.max(left, q.left); top = Math.max(top, q.top); right = Math.min(right, q.right); bottom = Math.min(bottom, q.bottom);
      }
    }
    return { left, top, right, bottom };
  }).filter((v) => v.right - v.left > 1 && v.bottom - v.top > 1);
  // Tap targets only: an element with pointer-events: none takes no taps (the touch .cmd,
  // where only its Copy label does).
  const inter = [...document.querySelectorAll('a[href], button, input:not([type=hidden]), select, textarea, summary, label[for], [role=button], .cp')]
    .filter((e) => shown(e) && getComputedStyle(e).pointerEvents !== 'none')
    .filter((e) => visibleRects(e).length > 0);
  const overlaps = [];
  for (let i = 0; i < inter.length; i++) {
    for (let j = i + 1; j < inter.length; j++) {
      const a = inter[i], b = inter[j];
      if (a.contains(b) || b.contains(a)) continue;
      // A label and its own control are one target.
      if ((a.htmlFor && a.htmlFor === b.id) || (b.htmlFor && b.htmlFor === a.id)) continue;
      let hit = null;
      for (const p of visibleRects(a)) for (const q of visibleRects(b)) {
        const ox = Math.min(p.right, q.right) - Math.max(p.left, q.left);
        const oy = Math.min(p.bottom, q.bottom) - Math.max(p.top, q.top);
        if (ox > 1 && oy > 1 && !hit) hit = Math.round(ox) + '×' + Math.round(oy);
      }
      if (hit) overlaps.push(name(a) + ' × ' + name(b) + ' (' + hit + ')');
    }
  }
  const box = (sel) => { const e = document.querySelector(sel); if (!e || !shown(e)) return null; const r = e.getBoundingClientRect(); return { top: r.top, bottom: r.bottom, h: r.height }; };
  return { scroll: document.documentElement.scrollWidth, client: w, clipped, overlaps: overlaps.slice(0, 6), overlapCount: overlaps.length,
    term: { cmds: box('.term-cmds'), howto: box('.howto') },
    rows: [...document.querySelectorAll('#list > li.row:not([hidden])')].filter(e => e.getBoundingClientRect().bottom <= innerHeight).length,
    hasList: !!document.getElementById('list') };
})()`;

// Runs the narrow-width checks on `paths` of `base`; `who` labels the run.
async function narrowRun(base, paths, who) {
  for (const path of paths) {
    for (const [width, height] of [[320, 568], [340, 640], [360, 640]]) {
      for (const scheme of ['light', 'dark']) {
        await load(base + path, { width, height, scheme });
        const n = await evaluate(narrowExpr);
        const at = `${width} ${scheme} ${who} ${path}`;
        check(n.scroll <= n.client, `${at}: no horizontal overflow (scrollWidth ${n.scroll}, client ${n.client})`);
        check(n.clipped.length === 0, `${at}: nothing clipped by the viewport ${n.clipped.join(', ')}`);
        check(n.overlapCount === 0, `${at}: no overlapping interactive elements ${n.overlaps.join(' | ')}`);
        if (n.term.cmds && n.term.howto) {
          // Neither wraps (one 44 px line each); "How to connect" is beside them when it fits
          // (overlap is checked above) and on its own line below when it doesn't.
          const below = n.term.howto.top >= n.term.cmds.bottom - 0.5;
          check(n.term.cmds.h <= 44.5 && n.term.howto.h <= 44.5,
            `${at}: ssh command + Copy and "How to connect" never wrap (${below ? 'own line' : 'one line'}; ${JSON.stringify(n.term)})`);
        }
        // < 360 px the home page drops the terminal line; the footer keeps the command.
        // Category pages keep it at every width.
        if (n.hasList) {
          const want = path !== '/' || width >= 360;
          const t = await evaluate(`(() => { const e = document.querySelector('.term'); return { shown: !!e && getComputedStyle(e).display !== 'none', foot: !!document.querySelector('.foot code') && document.querySelector('.foot code').textContent }; })()`);
          check(t.shown === want && t.foot === 'ssh tty.directory', `${at}: terminal line ${want ? 'shown' : 'hidden (home < 360 px)'}, footer keeps it (${JSON.stringify(t)})`);
        }
        if (n.hasList && scheme === 'light') console.log(`info ${width}x${height} ${who} ${path}: ${n.rows} full rows above the fold`);
        const name = (path.replace(/^\//, '').replace(/[/?=&]/g, '-') || 'home');
        if (scheme === 'light') writeFileSync(join(OUT, `${width}-${who}-${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
      }
    }
  }
}

// ---- WCAG 2.5.3 (label in name) for every copy button ----
// The accessible name comes from Chrome's accessibility tree (CDP), not from attributes.
// It must contain the visible text, in order; here that means exactly "<command> Copy",
// also while the label is invisible on desktop (opacity 0), and it must have no aria-label.
async function copyNames() {
  await send('Accessibility.enable');
  const n = await evaluate(`document.querySelectorAll('.cmd[role="button"]').length`);
  const out = [];
  for (let i = 0; i < n; i++) {
    const { result } = await send('Runtime.evaluate', { expression: `document.querySelectorAll('.cmd[role="button"]')[${i}]` });
    const ax = await send('Accessibility.getPartialAXTree', { objectId: result.objectId, fetchRelatives: false });
    const node = ax.nodes.find((x) => !x.ignored) || ax.nodes[0];
    const name = (node.name && node.name.value) || '';
    const info = await evaluate(`(() => { const el = document.querySelectorAll('.cmd[role="button"]')[${i}]; const cp = el.querySelector('.cp'); const cs = getComputedStyle(cp);
      const shows = !cp.hidden && cs.visibility === 'visible' && cs.opacity !== '0' && cs.display !== 'none';
      return { code: el.querySelector('code').textContent, label: cp.textContent, shows, aria: el.getAttribute('aria-label'), onScreen: !!el.offsetParent }; })()`);
    if (info.onScreen) out.push({ name, ...info });
  }
  return out;
}
const norm = (s) => s.replace(/\s+/g, ' ').trim().toLowerCase();
async function labelInName(at) {
  const names = await copyNames();
  const bad = names.filter((x) => {
    const visible = x.code + (x.shows ? ' ' + x.label : '');
    return x.aria !== null || !norm(x.name).includes(norm(visible)) || x.name !== `${x.code} ${x.label}`;
  });
  check(names.length > 0 && bad.length === 0,
    `${at}: ${names.length} copy buttons, each named "<command> Copy" containing its visible text (WCAG 2.5.3) ${bad.slice(0, 3).map((x) => JSON.stringify(x)).join(' ')}`);
}

// ---- Layout matrix ----
const overflowExpr = `(() => {
  const w = document.documentElement.clientWidth;
  // An element past the edge only matters if no ancestor clips it (e.g. ellipsis cells).
  const clipped = (e) => {
    for (let p = e.parentElement; p; p = p.parentElement) {
      const cs = getComputedStyle(p);
      if (cs.overflowX !== 'visible' && p.getBoundingClientRect().right <= w + 0.5) return true;
    }
    return false;
  };
  const off = [...document.querySelectorAll('body *')]
    .filter((e) => { const r = e.getBoundingClientRect(); return r.width && r.right > w + 0.5 && getComputedStyle(e).visibility !== 'hidden' && !clipped(e); })
    .slice(0, 5).map((e) => e.tagName.toLowerCase() + (e.className ? '.' + e.className : '') + ' right=' + Math.round(e.getBoundingClientRect().right));
  return { scroll: document.documentElement.scrollWidth, client: w, off };
})()`;

for (const width of [375, 768, 1280]) {
  for (const scheme of ['light', 'dark']) {
    errors = [];
    const height = width < 720 ? 1500 : 1000;
    await load(BASE + '/', { width, height, scheme });
    const o = await evaluate(overflowExpr);
    check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme}: no horizontal overflow (scrollWidth ${o.scroll}, client ${o.client}) ${o.off.join(', ')}`);
    const bg = await evaluate('getComputedStyle(document.body).backgroundColor');
    check(scheme === 'dark' ? bg === 'rgb(11, 11, 12)' : bg === 'rgb(255, 255, 255)', `${width} ${scheme}: background ${bg}`);
    const font = await evaluate(`document.fonts.check('14px "IBM Plex Sans"') && [...document.fonts].filter(f => f.status === 'loaded').map(f => f.family.replace(/"/g, '')).join(',')`);
    check(Boolean(font) && font.includes('IBM Plex Sans') && font.includes('Geist Mono'), `${width} ${scheme}: webfonts loaded (${font})`);
    // Wordmark, header sentence and name column share one left edge (dots hang outside).
    const edges = await evaluate(`[
      document.querySelector('.wordmark').getBoundingClientRect().left,
      document.querySelector('.lede').getBoundingClientRect().left,
      document.querySelector('#list > li.row:not([hidden]) .nm a').getBoundingClientRect().left,
    ]`);
    check(Math.max(...edges) - Math.min(...edges) < 0.5, `${width} ${scheme}: one left edge for wordmark, sentence, names (${edges.map((x) => x.toFixed(1)).join(', ')})`);
    const dot = await evaluate(`document.querySelector('#list > li.row:not([hidden]) .st').getBoundingClientRect().left`);
    check(dot >= 0 && dot < edges[0], `${width} ${scheme}: status dot hangs in the margin and stays on screen (x=${dot.toFixed(1)})`);
    const shot = await send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(OUT, `${width}-${scheme}.png`), Buffer.from(shot.data, 'base64'));
    check(errors.length === 0, `${width} ${scheme}: no console errors ${errors.join(' | ')}`);
  }
}

// ---- The list starts within the first viewport ----
for (const [width, height] of [[375, 667], [768, 1024], [1280, 800]]) {
  await load(BASE + '/', { width, height });
  const top = await evaluate(`document.querySelector('#list > li.row:not([hidden])').getBoundingClientRect().top`);
  const rowsIn = await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].filter(e => e.getBoundingClientRect().bottom <= innerHeight).length`);
  check(top < height, `${width}x${height}: first row starts at y=${Math.round(top)} (${rowsIn} full rows above the fold)`);
  if (width === 375) check(rowsIn >= 4, `375x667: at least 4 full rows above the fold (${rowsIn})`);
  const sshAbove = await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].filter(e => e.getBoundingClientRect().bottom <= innerHeight && e.dataset.protocol === 'ssh').length`);
  console.log(`info ${width}x${height}: ${sshAbove} SSH apps above the fold with the default sort`);
}

// ---- Mobile: filters disclosure, touch copy buttons, touch targets ----
await load(BASE + '/', { width: 375, height: 900 });
check(await evaluate(`matchMedia('(hover: none)').matches`), '375: touch emulation active (hover: none)');
const cpBox = await evaluate(`(() => { const c = document.querySelector('#list .cp'); const r = c.getBoundingClientRect(); const cs = getComputedStyle(c);
  return { vis: cs.visibility, h: r.height, border: cs.borderTopWidth, color: cs.color, fg2: getComputedStyle(document.querySelector('.tg') || document.body).color }; })()`);
check(cpBox.vis === 'visible' && cpBox.h >= 44 && cpBox.border === '0px' && cpBox.color === cpBox.fg2,
  `375 touch: visible, light copy target (44px, no border, --fg-2) (${JSON.stringify(cpBox)})`);
const termCp = await evaluate(`(() => { const c = document.querySelector('.term .cp'); const cs = getComputedStyle(c); return { h: c.getBoundingClientRect().height, border: cs.borderTopWidth }; })()`);
check(termCp.h >= 44 && termCp.border === '0px', `375 touch: header ssh copy is light too (${JSON.stringify(termCp)})`);
// Tight rhythm: no-tagline rows put the command line 6 px under the name line, while the
// name link and the Copy label keep 44 px hit areas; a tap on "Copy" lands on the copy target.
const rhythm = await evaluate(`(() => {
  const row = [...document.querySelectorAll('#list > li.row:not([hidden])')].find(r => !r.querySelector('.tg'));
  const a = row.querySelector('.nm a'), cm = row.querySelector('.cm'), cp = row.querySelector('.cp');
  const ar = a.getBoundingClientRect(), cmr = cm.getBoundingClientRect(), cpr = cp.getBoundingClientRect();
  const pad = parseFloat(getComputedStyle(a).paddingBottom);
  const hit = document.elementFromPoint(cpr.left + cpr.width / 2, cpr.top + cpr.height / 2);
  const nameHit = document.elementFromPoint(ar.left + 5, ar.top + ar.height / 2);
  return { slug: row.id, gap: Math.round(cmr.top - (ar.bottom - pad)), nameH: ar.height, cpH: cpr.height, rowH: Math.round(row.getBoundingClientRect().height),
    cpHit: !!(hit && hit.closest('.cmd')), nameHitOk: !!(nameHit && nameHit.closest('.nm a')) };
})()`);
check(rhythm.gap >= 4 && rhythm.gap <= 6 && rhythm.nameH >= 44 && rhythm.cpH >= 44, `375: no-tagline row is tight (gap ${rhythm.gap}px, row ${rhythm.rowH}px) with 44 px hit areas (${JSON.stringify(rhythm)})`);
check(rhythm.cpHit && rhythm.nameHitOk, `375: taps land on the right targets (${JSON.stringify(rhythm)})`);
const termCmds = await evaluate(`[...document.querySelectorAll('.term .cmd')].filter(c => c.offsetParent).map(c => c.dataset.copy + ':' + getComputedStyle(c.querySelector('.cp')).visibility)`);
check(termCmds.join(' ') === 'ssh tty.directory:visible', `375: terminal block is ssh only, with a visible copy button (${termCmds.join(' ')})`);
const termLines = await evaluate(`(() => { const t = document.querySelector('.term').getBoundingClientRect(); return Math.round(t.height); })()`);
check(termLines <= 48, `375: terminal block is one line (${termLines}px tall)`);
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display === 'none'`), '375: filters collapsed by default');
await evaluate(`document.querySelector('.ft-label').click()`);
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display !== 'none'`), '375: Filters control opens the filters');
const shotF = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '375-filters-open.png'), Buffer.from(shotF.data, 'base64'));
check(await evaluate(`[...document.querySelectorAll('.msort .sort')].filter(a => a.offsetParent).length === 3`), '375: sort links available in the Filters panel');
const small = await evaluate(`[...document.querySelectorAll('.cp, .ft-label, #q, select, .nm a, .tab, .howto, .nav a, .msort .sort')].filter(e => e.offsetParent && e.getBoundingClientRect().height < 44).map(e => e.className || e.tagName)`);
check(small.length === 0, `375: touch targets >= 44px tall (${small.join(', ') || 'none too small'})`);

// ---- Desktop copy affordance: label only on hover ----
await load(BASE + '/', { width: 1280, height: 900 });
check(await evaluate(`matchMedia('(hover: hover)').matches`), '1280: hover-capable');
// Hidden with opacity (not visibility) so "Copy" stays in the accessible name, and inert.
check(await evaluate(`(() => { const cs = getComputedStyle(document.querySelector('#aardwolf .cp')); return cs.opacity === '0' && cs.pointerEvents === 'none'; })()`), '1280: "Copy" label hidden until hover (opacity 0, takes no clicks)');
check(await evaluate(`getComputedStyle(document.querySelector('#aardwolf .cp')).borderTopWidth === '0px'`), '1280: no bordered button');
const box = await evaluate(`(() => { const r = document.querySelector('#aardwolf code').getBoundingClientRect(); return { x: r.left + 5, y: r.top + r.height / 2 }; })()`);
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: box.x, y: box.y });
await sleep(50);
check(await evaluate(`(() => { const cs = getComputedStyle(document.querySelector('#aardwolf .cp')); return cs.opacity === '1' && cs.visibility === 'visible'; })()`), '1280: "Copy" label appears on row hover');
const shotHover = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-hover.png'), Buffer.from(shotHover.data, 'base64'));

// ---- Keyboard, filters, copy (JS on) ----
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
const origin = new URL(BASE).origin;
await send('Browser.grantPermissions', { origin, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'] }).catch(() => {});
const key = async (k, code = k, vk = k.toUpperCase().charCodeAt(0)) => {
  const text = k.length === 1 ? k : undefined;
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code, text, windowsVirtualKeyCode: vk });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk });
  await sleep(30);
};
const active = () => evaluate(`document.activeElement.id || document.activeElement.tagName`);
const visibleSlugs = () => evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].map(e => e.id)`);
check((await evaluate(`[...document.querySelectorAll('.cmd')].every(b => b.getAttribute('role') === 'button' && b.tabIndex === 0 && !b.querySelector('.cp').hidden)`)), 'commands become copy buttons with JS');
check(!(await evaluate(`document.querySelector('.keyhint').hidden`)), 'shortcut hint revealed by JS');
check(await evaluate(`(() => { const c = document.querySelector('#discworld code'); return c.scrollWidth <= c.clientWidth; })()`), '1280: a 36-char command fits without truncation');

const first = (await visibleSlugs())[0];
await key('j', 'KeyJ');
check(await active() === first, `j focuses first row (${await active()})`);
await key('j', 'KeyJ');
const second = (await visibleSlugs())[1];
check(await active() === second, `j moves to second row (${await active()})`);
await key('k', 'KeyK');
check(await active() === first, 'k moves back');
// D61: a copy sends one count beacon for the listing (POST, same origin), and nothing else.
const copyReqs = [];
const onCopyReq = (m) => {
  if (m.method === 'Network.requestWillBeSent' && m.params.request.url.includes('/api/copy/')) {
    copyReqs.push(m.params.request.method + ' ' + new URL(m.params.request.url).pathname);
  }
};
listeners.push(onCopyReq);
await send('Network.enable');
await key('c', 'KeyC');
await sleep(300);
check(copyReqs.length === 1 && copyReqs[0] === `POST /api/copy/${first}`, `a copy sends one count beacon (${copyReqs.join(', ')})`);
listeners.splice(listeners.indexOf(onCopyReq), 1);
const btnText = await evaluate(`document.getElementById(${JSON.stringify(first)}).querySelector('.cp').textContent`);
check(btnText === 'Copied', `c copies focused row's command (button says ${btnText})`);
const clip = await evaluate(`navigator.clipboard.readText().catch(e => 'ERR ' + e)`);
const expected = await evaluate(`document.getElementById(${JSON.stringify(first)}).querySelector('.cmd').dataset.copy`);
check(clip === expected, `clipboard holds "${expected}" (got "${clip}")`);
check((await evaluate(`document.getElementById('announce').textContent`)) === `Copied: ${expected}`, 'copy is announced to screen readers');
await sleep(1300);
check(await evaluate(`document.getElementById(${JSON.stringify(first)}).querySelector('.cp').textContent`) === 'Copy', 'label resets after 1.2s');
// Clicking the command text itself copies.
await evaluate(`document.querySelector('#achaea code').click()`);
await sleep(100);
check((await evaluate(`navigator.clipboard.readText()`)) === 'telnet achaea.com', 'clicking the command text copies it');
await evaluate(`document.querySelector('.term .cmd').click()`);
await sleep(100);
check((await evaluate(`navigator.clipboard.readText()`)) === 'ssh tty.directory', 'terminal line command copies');

// Sticky column headers: desktop only (≥ 1024px), nothing else sticky.
await load(BASE + '/', { width: 1280, height: 800 });
const headBefore = await evaluate(`(() => { const r = document.querySelector('.head').getBoundingClientRect(); return { top: Math.round(r.top + scrollY), h: Math.round(r.height) }; })()`);
await evaluate(`window.scrollTo(0, 1500)`);
await sleep(100);
const stuck = await evaluate(`(() => { const h = document.querySelector('.head'); const cs = getComputedStyle(h); const r = h.getBoundingClientRect();
  // Popups (the shortcut list, the greeting popup) are fixed by design, not sticky.
  const others = [...document.querySelectorAll('body *')].filter(e => e !== h && ['sticky', 'fixed'].includes(getComputedStyle(e).position) && !e.closest('#keys') && !e.classList.contains('tp-pop')).map(e => e.className);
  return { pos: cs.position, top: Math.round(r.top), bg: cs.backgroundColor, border: cs.borderBottomWidth + ' ' + cs.borderBottomStyle, others }; })()`);
check(stuck.pos === 'sticky' && stuck.top === 0 && stuck.border === '1px solid' && stuck.bg !== 'rgba(0, 0, 0, 0)', `1280: column headers stick to the top with their hairline (${JSON.stringify(stuck)})`);
check(stuck.others.length === 0, `1280: nothing else is sticky (${stuck.others.join(', ')})`);
await evaluate(`window.scrollTo(0, 0)`);
check((await evaluate(`Math.round(document.querySelector('.head').getBoundingClientRect().top + scrollY)`)) === headBefore.top, `1280: no layout shift from sticky (head at y=${headBefore.top})`);
for (const width of [768, 375]) {
  await load(BASE + '/', { width, height: 800 });
  const pos = await evaluate(`getComputedStyle(document.querySelector('.head')).position`);
  check(pos !== 'sticky', `${width}: column headers are not sticky (${pos})`);
}
// A deep-linked row lands below the sticky header, not under it.
await load(BASE + '/#bramblewood-muck', { width: 1280, height: 800 });
await sleep(600);
const dl = await evaluate(`(() => { const r = document.getElementById('bramblewood-muck').getBoundingClientRect(); const h = document.querySelector('.head').getBoundingClientRect(); return { row: Math.round(r.top), head: Math.round(h.bottom), scrolled: scrollY > 0 }; })()`);
check(!dl.scrolled || dl.row >= dl.head - 1, `1280: deep-linked row is not hidden under the sticky header (${JSON.stringify(dl)})`);

// Phone (375, touch): tapping Copy on the most-truncated command copies the full command.
await load(BASE + '/', { width: 375, height: 812 });
await send('Browser.grantPermissions', { origin, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'] }).catch(() => {});
const cut = await evaluate(`(() => {
  const rows = [...document.querySelectorAll('#list > li.row:not([hidden])')].map(r => { const c = r.querySelector('.cmd code'); return { id: r.id, over: c.scrollWidth - c.clientWidth, shown: c.textContent, full: r.querySelector('.cmd').dataset.copy }; });
  rows.sort((a, b) => b.over - a.over);
  const t = rows[0]; const el = document.getElementById(t.id).querySelector('.cp'); el.scrollIntoView({ block: 'center' });
  const b = el.getBoundingClientRect(); return { ...t, x: b.left + b.width / 2, y: b.top + b.height / 2 };
})()`);
check(cut.over > 0, `375: a command is visibly truncated (${cut.id}, ${cut.over}px cut)`);
for (const type of ['touchStart', 'touchEnd']) {
  await send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x: cut.x, y: cut.y }] });
}
await sleep(300);
const phoneClip = await evaluate(`navigator.clipboard.readText().catch(e => 'ERR ' + e)`);
check(phoneClip === cut.full, `375: tapping Copy copies the full command "${cut.full}" (got "${phoneClip}")`);

await key('?', 'Slash', 191);
check(await evaluate(`!document.getElementById('keys').hidden`), '? opens shortcut list');
await key('Escape', 'Escape', 27);
check(await evaluate(`document.getElementById('keys').hidden`), 'Esc closes shortcut list');

await key('/', 'Slash', 191);
check(await active() === 'q', '/ focuses search');
await send('Input.insertText', { text: 'bbs' });
await sleep(50);
let v = await visibleSlugs();
check(v.length > 0 && v.length < 20 && (await evaluate('location.search')) === '?q=bbs', `typing filters instantly (${v.length} rows, url ${await evaluate('location.search')})`);
await key('j', 'KeyJ');
check(await evaluate(`document.getElementById('q').value`) === 'bbsj', 'shortcuts disabled while typing');
await key('Escape', 'Escape', 27);
v = await visibleSlugs();
check(await evaluate(`document.getElementById('q').value`) === '' && v.length > 30, 'Esc clears search');

// Default is players online (D50, 0.3.4); sort by clicking the Likes header (popular, D25).
v = await visibleSlugs();
check(v[0] === 'glasswater-shores' && v[1] === 'aardwolf', `default sort is players (${v.slice(0, 3)})`);
const sortState0 = await evaluate(`[...document.querySelectorAll('.head .sort')].map(a => (a.getAttribute('aria-current') === 'true' ? 'current' : 'none') + ':' + a.textContent.replace('Sort by ', '').trim())`);
check(sortState0.join(' ') === 'current:Online↓ none:Uptime none:Likes', `Online is marked as the default (${sortState0.join(' ')})`);
await evaluate(`document.querySelector('.head .sort[data-sort=popular]').click()`);
v = await visibleSlugs();
check(v[0] === 'glasswater-shores' && v[1] === 'pixelwar' && (await evaluate('location.search')) === '?sort=popular', `Likes header sorts (${v.slice(0, 3)})`);
const sortState = await evaluate(`[...document.querySelectorAll('.head .sort')].map(a => (a.getAttribute('aria-current') === 'true' ? 'current' : 'none') + ':' + a.textContent.replace('Sort by ', '').trim())`);
check(sortState.join(' ') === 'none:Online none:Uptime current:Likes↓', `aria-current and indicator follow (${sortState.join(' ')})`);
// Kind by clicking a tab.
await evaluate(`document.querySelector('.tab[data-kind=pubnix]').click()`);
v = await visibleSlugs();
const kinds = await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].map(e => e.dataset.kind)`);
check(v.length >= 4 && kinds.every((k) => k === 'pubnix'), `Pubnix tab shows only pubnix (${v.join(' ')})`);
check(await evaluate(`document.querySelector('.tab[data-kind=pubnix]').getAttribute('aria-current') === 'true' && !document.querySelector('.tab[data-kind=""]').hasAttribute('aria-current')`), 'active tab marked with aria-current');
check(await evaluate(`document.querySelector('.head .sort[data-sort=uptime]').getAttribute('href')`) === '/pubnix?sort=uptime', 'header links keep the kind (on its category page, D40)');
await evaluate(`document.querySelector('.tab[data-kind=""]').click()`);
const before = (await visibleSlugs()).length;
check(!(await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].some(e => e.dataset.dormant === '1')`)), 'dormant rows hidden by default');
await evaluate(`document.querySelector('.ft-label').click()`);
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display !== 'none'`), '1280: Filters opens');
await evaluate(`document.querySelector('input[name=dormant]').click()`);
check((await evaluate(`document.getElementById('fcount').textContent`)) === ' · 1', 'Filters shows the active filter count');
const shotFilters = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-filters-open.png'), Buffer.from(shotFilters.data, 'base64'));
const after = (await visibleSlugs()).length;
check(after > before && (await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].some(e => e.dataset.dormant === '1')`)), `Include dormant shows dormant rows (${before} -> ${after})`);
check((await evaluate('location.search')) === '?dormant=1&sort=popular', `URL reflects state (${await evaluate('location.search')})`);
// ---- M6.5 (D32): Multi-user only ----
check(!(await evaluate(`document.getElementById('haiku').hidden`)), 'single-user apps are listed by default');
await evaluate(`document.querySelector('input[name=multi]').click()`);
check(await evaluate(`document.getElementById('haiku').hidden`), 'Multi-user only hides single-user apps');
check((await evaluate(`document.getElementById('fcount').textContent`)) === ' · 2', 'Filters count includes Multi-user only');
check((await evaluate('location.search')) === '?multi=1&dormant=1&sort=popular', `URL reflects Multi-user only (${await evaluate('location.search')})`);
writeFileSync(join(OUT, '1280-filters-multi-user.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
await evaluate(`document.querySelector('input[name=multi]').click()`);
check(!(await evaluate(`document.getElementById('haiku').hidden`)), 'turning it off shows them again');
check(errors.length === 0, `keyboard run: no console errors ${errors.join(' | ')}`);

// ---- M5: inline expand, deep links, Start here, private connect ----
errors = [];
await send('Runtime.evaluate', { expression: `try { localStorage.removeItem('ttyd.privateConnect') } catch (e) {}` });
await load(BASE + '/', { width: 1280, height: 1000 });
const expState = (slug) => evaluate(`(() => { const r = document.getElementById(${JSON.stringify(slug)}); const x = document.getElementById('exp-' + ${JSON.stringify(slug)});
  return { expanded: r.getAttribute('aria-expanded'), exp: !!x && !x.hidden, loaded: !!(x && x.querySelector('.xp .sl')), next: !!x && r.nextElementSibling === x,
           strip: !!(x && x.querySelector('svg[role=img] rect')), path: location.pathname }; })()`);
// Click on a non-link part of the row.
await evaluate(`document.querySelector('#aardwolf .kd').click()`);
await sleep(400);
let ex = await expState('aardwolf');
check(ex.expanded === 'true' && ex.exp && ex.loaded && ex.next && ex.strip, `clicking a row expands it with the fragment (${JSON.stringify(ex)})`);
await evaluate(`document.querySelector('#aardwolf .kd').click()`);
await sleep(100);
ex = await expState('aardwolf');
check(ex.expanded === 'false' && !ex.exp, 'clicking again collapses it');
// Clicking the name expands in place (no navigation); several rows can be open.
await evaluate(`document.querySelector('#pixelwar .nm a').click()`);
await evaluate(`document.querySelector('#achaea .kd').click()`);
await sleep(400);
const two = [await expState('pixelwar'), await expState('achaea')];
check(two.every((s) => s.expanded === 'true' && s.loaded) && two[0].path === '/', `name click expands in place; multiple open (${JSON.stringify(two)})`);
check(!(await evaluate(`!!document.querySelector('#exp-pixelwar .chart.players')`)), 'SSH app expansion has no players chart');
// Keyboard: Enter / o toggle the focused row; Esc collapses.
await evaluate(`document.getElementById('discworld').focus()`);
await key('Enter', 'Enter', 13);
await sleep(400);
check((await expState('discworld')).expanded === 'true', 'Enter expands the focused row');
await key('o', 'KeyO');
check((await expState('discworld')).expanded === 'false', 'o collapses it');
await key('o', 'KeyO');
await sleep(300);
await key('Escape', 'Escape', 27);
check((await expState('discworld')).expanded === 'false', 'Esc collapses the focused row');
// The expansion follows its row through filtering and sorting.
await evaluate(`document.querySelector('.tab[data-kind=bbs]').click()`);
check(!(await expState('achaea')).exp, 'expansion hides with its row when filtered out');
await evaluate(`document.querySelector('.tab[data-kind=""]').click()`);
check((await expState('achaea')).exp, 'and comes back with it');
await evaluate(`document.querySelector('.head .sort[data-sort=uptime]').click()`);
check((await expState('achaea')).next, 'expansion stays right after its row when re-sorted');
await evaluate(`document.querySelector('.head .sort[data-sort=popular]').click()`);
const shotExp = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-expanded.png'), Buffer.from(shotExp.data, 'base64'));
// Start here jumps to the row and expands it.
await evaluate(`document.querySelector('.start a.jump[data-slug=sdf-public-access-unix-system]').click()`);
await sleep(400);
ex = await expState('sdf-public-access-unix-system');
check(ex.expanded === 'true' && ex.path === '/', `Start here opens the row in place (${JSON.stringify(ex)})`);
check(errors.length === 0, `expand run: no console errors ${errors.join(' | ')}`);

// Deep link.
errors = [];
await load(BASE + '/#starport-kessel', { width: 1280, height: 900 });
await sleep(500);
const deep = await evaluate(`(() => { const r = document.getElementById('starport-kessel'); const b = r.getBoundingClientRect();
  return { expanded: r.getAttribute('aria-expanded'), inView: b.top >= 0 && b.top < innerHeight, focused: document.activeElement === r }; })()`);
check(deep.expanded === 'true' && deep.inView && deep.focused, `/#slug opens, scrolls to and focuses the row (${JSON.stringify(deep)})`);
check(errors.length === 0, `deep link: no console errors ${errors.join(' | ')}`);

// Private connect.
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
const pcState = () => evaluate(`(() => ({
  shown: !document.getElementById('pc').hidden && getComputedStyle(document.getElementById('pc')).visibility === 'visible',
  sdf: document.querySelector('#sdf-public-access-unix-system code').textContent,
  sdfCopy: document.querySelector('#sdf-public-access-unix-system .cmd').dataset.copy,
  chat: document.querySelector('#ssh-chat code').textContent,
  kid: getComputedStyle(document.querySelector('#ssh-chat .kid')).display,
  aard: document.querySelector('#aardwolf code').textContent,
}))()`);
let pcs = await pcState();
check(pcs.shown && pcs.sdf === 'ssh new@sdf.org' && pcs.kid === 'none', `private connect off by default (${JSON.stringify(pcs)})`);
await evaluate(`document.getElementById('pc-on').click()`);
pcs = await pcState();
const PRIV = 'ssh -o PubkeyAuthentication=no -o ForwardAgent=no new@sdf.org';
check(pcs.sdf === PRIV && pcs.sdfCopy === PRIV, `on: SSH rows show and copy the private form (${pcs.sdf})`);
check(pcs.chat === 'ssh chat.shazow.net' && pcs.kid !== 'none', `on: key-identity app unchanged, with its note (${JSON.stringify(pcs)})`);
check(pcs.aard === 'telnet aardmud.org', 'on: telnet unchanged');
await evaluate(`document.querySelector('#sdf-public-access-unix-system .cmd').click()`);
await sleep(100);
check((await evaluate(`navigator.clipboard.readText()`)) === PRIV, 'copying copies the private form');
const shotPc = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-private-connect.png'), Buffer.from(shotPc.data, 'base64'));
await load(BASE + '/', { width: 1280, height: 1000 });
pcs = await pcState();
check(pcs.sdf === PRIV && (await evaluate(`document.getElementById('pc-on').checked`)), 'the setting persists across reloads (localStorage)');
await evaluate(`document.getElementById('pc-on').click()`);
pcs = await pcState();
check(pcs.sdf === 'ssh new@sdf.org' && pcs.kid === 'none', 'off again: plain commands');
check(errors.length === 0, `private connect: no console errors ${errors.join(' | ')}`);

// App page and expanded row on a phone, plus app pages without JS.
await load(BASE + '/a/glasswater-shores', { width: 1280, height: 1000 });
writeFileSync(join(OUT, '1280-app-page.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
// 0.3.0: the history chart (players line and uptime bars) replaces the strip and sparkline.
check(await evaluate(`!!document.querySelector('.chart.range polyline.spark') && document.querySelectorAll('.chart.range rect').length > 0 && document.title === 'Glasswater Shores · tty.directory'`), 'app page renders charts and title');
await load(BASE + '/a/old-gods-mush', { width: 375, height: 900 });
writeFileSync(join(OUT, '375-app-page-dormant.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
const o375 = await evaluate(overflowExpr);
check(o375.scroll <= o375.client && o375.off.length === 0, `375 app page: no horizontal overflow ${o375.off.join(', ')}`);
await load(BASE + '/', { width: 375, height: 900 });
await evaluate(`document.querySelector('#glasswater-shores .nm a').click()`);
await sleep(400);
await evaluate(`document.getElementById('glasswater-shores').scrollIntoView()`);
writeFileSync(join(OUT, '375-expanded.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
const o375b = await evaluate(overflowExpr);
check(o375b.scroll <= o375b.client && o375b.off.length === 0, `375 expanded row: no horizontal overflow ${o375b.off.join(', ')}`);
await load(BASE + '/', { width: 1280, height: 1000, js: false });
check((await evaluate(`document.querySelector('#aardwolf .nm a').getAttribute('href')`)) === '/a/aardwolf', 'no-JS: names link to /a/<slug>');
check(await evaluate(`getComputedStyle(document.getElementById('pc')).visibility === 'hidden'`), 'no-JS: private connect toggle not usable/visible');

// ---- Static player counts (D52) and capitalized kinds (D53) ----
for (const scheme of ['light', 'dark']) {
  await load(BASE + '/', { width: 1280, height: 1000, scheme });
  const st = await evaluate(`(() => {
    const s = document.querySelector('#bramblewood-muck .pl'), n = document.querySelector('#aardwolf .pl');
    const probe = document.createElement('span'); probe.style.color = 'var(--fg-3)'; document.body.appendChild(probe);
    const fg3 = getComputedStyle(probe).color; probe.remove();
    return { cls: s.className, title: s.getAttribute('title'), color: getComputedStyle(s).color, normal: getComputedStyle(n).color, fg3,
      kinds: [...new Set([...document.querySelectorAll('#list .kd')].map(k => k.textContent))].sort().join(' '),
      opts: [...document.querySelectorAll('select[name=protocol] option, select[name=access] option, select[name=status] option')].map(o => o.textContent + '=' + o.value).join(' ') }; })()`);
  check(st.cls === 'pl ps' && st.title === "This count hasn't changed in 48 hours and may not be live", `${scheme}: static count has the class and tooltip (${st.cls} / ${st.title})`);
  check(st.color === st.fg3 && st.color !== st.normal, `${scheme}: static count is dimmed (${st.color} vs ${st.normal})`);
  check(st.kinds === 'App BBS MUD Other Pubnix' || st.kinds === 'App BBS MUD Pubnix', `${scheme}: kinds are capitalized (${st.kinds})`);
  check(st.opts.includes('SSH=ssh') && st.opts.includes('Telnet + TLS=telnet+tls') && st.opts.includes('Open=open') && st.opts.includes('Up=up'), `${scheme}: filter options capitalized, values lowercase (${st.opts})`);
}
// D55: no count is a dimmed "–" with a tooltip; D54: no uptime figure is a dimmed "new".
const blanks = await evaluate(`(() => {
  const c = (sel) => { const e = document.querySelector(sel); return e.className + '|' + e.getAttribute('title') + '|' + e.textContent; };
  const empty = [...document.querySelectorAll('#list > li.row')].filter(r => !r.querySelector('.pl').textContent || !r.querySelector('.ut').textContent).map(r => r.id);
  return { pl: c('#pixelwar .pl'), ut: c('#nullspace .ut'), empty, dim: getComputedStyle(document.querySelector('#nullspace .ut')).color }; })()`);
check(blanks.pl === "pl pn|This server doesn't report a player count (MSSP)|–No player count. This server doesn't report a player count (MSSP)", `no count: dimmed dash with tooltip (${blanks.pl})`);
check(blanks.ut === 'ut un|Checked for less than a day|new uptime. Checked for less than a day', `no uptime figure: dimmed "new" with tooltip (${blanks.ut})`);
check(blanks.empty.length === 0, `no row has a blank Online or Uptime cell (${blanks.empty.slice(0, 5)})`);
// D57: the Language filter, client-side, with the URL; D58: the English name in the row.
await evaluate(`(() => { document.querySelector('.ft-label').click(); const s = document.querySelector('select[name=language]'); s.value = 'swedish'; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
const swedish = await visibleSlugs();
check(swedish.length === 1 && swedish[0] === 'kolmardens-fyrtorn' && (await evaluate('location.search')) === '?language=swedish', `language filter: Swedish only, in the URL (${swedish}, ${await evaluate('location.search')})`);
check((await evaluate(`document.querySelector('#kolmardens-fyrtorn .tg').textContent`)) === 'Kolmården Lighthouse', 'the English name takes the tagline\'s place in the row');
await evaluate(`(() => { const s = document.querySelector('select[name=language]'); s.value = ''; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
const order0 = await visibleSlugs();
check(order0.indexOf('bramblewood-muck') > order0.indexOf('ironhold'), 'static count sorts below lower live counts');
await load(BASE + '/a/bramblewood-muck', { width: 375, height: 900, scheme: 'dark' });
const slStatic = await evaluate(`(() => { const p = document.querySelector('.sl .ps'); return p ? p.textContent + '|' + p.getAttribute('title') : null; })()`);
check(slStatic === "71 online|This count hasn't changed in 48 hours and may not be live", `app page: static count dimmed with tooltip (${slStatic})`);
check((await evaluate(`[...document.querySelectorAll('dt')].find(d => d.textContent === 'Kind').nextElementSibling.textContent`)) === 'MUD · Telnet', 'app page: Kind line capitalized');

// ---- Live status refresh (/api/status.json), served a modified copy via DevTools ----
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
const real = await (await fetch(BASE + '/api/status.json')).json();
check(real.apps && real.apps.aardwolf && real.apps.aardwolf.status === 'up', 'status.json has the rows');
const fake = JSON.parse(JSON.stringify(real));
Object.assign(fake.apps.aardwolf, { status: 'down', label: 'Down', title: 'Down · checked just now', players: 7, players_text: '7' });
// D52: a count turns static, and the static one recovers.
check(real.apps['bramblewood-muck'] && real.apps['bramblewood-muck'].players_static === true, 'status.json flags the static count');
fake.apps.discworld.players_static = true;
delete fake.apps['bramblewood-muck'].players_static;
// D54/D55: a count disappears and an uptime figure arrives, with a partial period.
delete fake.apps.achaea.players; delete fake.apps.achaea.players_text;
Object.assign(fake.apps.nullspace, { uptime30: 97.5, uptime_text: '97.5%', uptime_days: 1 });
fake.live_count_text = '99';
const fakeBody = Buffer.from(JSON.stringify(fake)).toString('base64');
listeners.push((m) => {
  if (m.method === 'Fetch.requestPaused') {
    send('Fetch.fulfillRequest', { requestId: m.params.requestId, responseCode: 200,
      responseHeaders: [{ name: 'Content-Type', value: 'application/json' }], body: fakeBody });
  }
});
await send('Fetch.enable', { patterns: [{ urlPattern: '*/api/status.json*' }] });
const orderBefore = await visibleSlugs();
await evaluate(`document.dispatchEvent(new Event('visibilitychange'))`);
await sleep(500);
const refreshed = await evaluate(`(() => { const r = document.getElementById('aardwolf'); const st = r.querySelector('.st'); return {
  status: r.dataset.status, cls: st.className, label: st.getAttribute('aria-label'), title: st.getAttribute('title'),
  pl: r.querySelector('.pl').textContent, live: document.getElementById('live-n').textContent }; })()`);
check(refreshed.status === 'down' && refreshed.cls === 'st st-down' && refreshed.label === 'Down' && refreshed.title === 'Down · checked just now', `refresh updates the status dot in place (${JSON.stringify(refreshed)})`);
check(refreshed.pl === '7 online' && refreshed.live === '99', `refresh updates players and header counts (${refreshed.pl} / ${refreshed.live})`);
const staticAfter = await evaluate(`(() => { const d = document.querySelector('#discworld .pl'), b = document.querySelector('#bramblewood-muck .pl');
  return { d: d.className + '|' + d.getAttribute('title') + '|' + d.textContent, b: b.className + '|' + b.getAttribute('title') + '|' + b.textContent }; })()`);
check(staticAfter.d === "pl ps|This count hasn't changed in 48 hours and may not be live|98 online. This count hasn't changed in 48 hours and may not be live", `refresh dims a count that turned static (${staticAfter.d})`);
check(staticAfter.b === 'pl|null|71 online', `refresh undims a count that changed (${staticAfter.b})`);
const blanksAfter = await evaluate(`(() => { const c = (sel) => { const e = document.querySelector(sel); return e.className + '|' + e.getAttribute('title') + '|' + e.textContent; };
  return { pl: c('#achaea .pl'), ut: c('#nullspace .ut') }; })()`);
check(blanksAfter.pl === "pl pn|This server doesn't report a player count (MSSP)|–No player count. This server doesn't report a player count (MSSP)", `refresh shows the dash when a count goes (${blanksAfter.pl})`);
check(blanksAfter.ut === 'ut|Over the last 1 day|97.5% uptime, 1 day', `refresh replaces "new" with a figure and its period (${blanksAfter.ut})`);
const orderAfter = await visibleSlugs();
check(JSON.stringify(orderBefore) === JSON.stringify(orderAfter), 'refresh never reorders or hides rows');
await send('Fetch.disable');
// The refreshed status is used by the next filter action.
await evaluate(`(() => { document.querySelector('.ft-label').click(); const s = document.querySelector('select[name=status]'); s.value = 'up'; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
check(await evaluate(`document.getElementById('aardwolf').hidden`), 'next filter action uses the refreshed status');
check(errors.length === 0, `refresh run: no console errors ${errors.join(' | ')}`);

// ---- 0.3.9: the header is one row, logged out (logged in: see the DB-backed block) ----
for (const scheme of ['light', 'dark']) {
  for (const width of [320, 375, 414, 600, 1280]) {
    await load(BASE + '/about', { width, height: 800, scheme });
    await checkHeader(`${width} ${scheme} logged out`, (items) => items.join(' ') === 'Random Submit Log in');
  }
}

// ---- JS disabled ----
errors = [];
await load(BASE + '/?kind=bbs', { width: 1280, height: 1000, js: false });
const noJs = await evaluate(`(() => ({
  shown: [...document.querySelectorAll('#list > li')].filter(e => getComputedStyle(e).display !== 'none').map(e => e.dataset.kind),
  copyHidden: [...document.querySelectorAll('.cp')].every(b => getComputedStyle(b).visibility === 'hidden'),
}))()`);
check(noJs.shown.length > 0 && noJs.shown.every((k) => k === 'bbs'), `no-JS: server filter works (${noJs.shown.length} bbs rows)`);
check(noJs.copyHidden, 'no-JS: inert copy labels are invisible (space reserved)');
check(await evaluate(`[...document.querySelectorAll('.cmd')].every(c => !c.hasAttribute('role') && !c.hasAttribute('tabindex'))`), 'no-JS: commands are plain text, not fake buttons');
const pubnixHref = await evaluate(`document.querySelector('.tab[data-kind=pubnix]').getAttribute('href')`);
check(pubnixHref === '/pubnix', `no-JS: tabs are real links to category pages (${pubnixHref})`);
check((await evaluate('location.pathname')) === '/bbs', `no-JS: /?kind=bbs redirected to /bbs (${await evaluate('location.pathname')})`);
const uptimeHref = await evaluate(`document.querySelector('.head .sort[data-sort=uptime]').getAttribute('href')`);
check(uptimeHref === '/bbs?sort=uptime', `no-JS: sort headers are real links (${uptimeHref})`);
await load(BASE + uptimeHref, { width: 1280, height: 1000, js: false });
const noJsOrder = await evaluate(`[...document.querySelectorAll('#list > li')].filter(e => getComputedStyle(e).display !== 'none').map(e => e.id)`);
check(noJsOrder[0] === 'qsl-board', `no-JS: following the Uptime header sorts server-side (${noJsOrder.slice(0, 3)})`);
check(await evaluate(`document.querySelector('.keyhint').hidden`), 'no-JS: shortcut hint not shown');
const shotNoJs = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-nojs-kind-bbs.png'), Buffer.from(shotNoJs.data, 'base64'));
await load(BASE + '/', { width: 375, height: 900, js: false });
await evaluate(`document.querySelector('.ft-label').click()`).catch(() => {});
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display !== 'none'`), 'no-JS 375: Filters disclosure still works');
await load(BASE + '/?multi=1', { width: 1280, height: 1000, js: false });
check(await evaluate(`getComputedStyle(document.getElementById('haiku')).display === 'none' && document.querySelector('input[name=multi]').checked`), 'no-JS: ?multi=1 filters server-side and the box is checked');
check(errors.length === 0, `no-JS run: no console errors ${errors.join(' | ')}`);

// ---- Tabular numerals in use ----
await load(BASE + '/', { width: 1280, height: 1000 });
const widths = await evaluate(`(() => {
  const s = document.createElement('span'); s.className = 'pl'; document.body.appendChild(s);
  const w = [...'0123456789'].map(d => { s.textContent = d.repeat(8); return s.getBoundingClientRect().width; });
  s.remove(); return w;
})()`);
check(new Set(widths.map((w) => w.toFixed(2))).size === 1, `numeric cells use tabular digits (widths ${[...new Set(widths.map((w) => w.toFixed(2)))].join(', ')})`);

// ---- Type roles (SPEC §12.3) ----
const roles = await evaluate(`(() => {
  const st = (sel) => { const e = document.querySelector(sel); const c = getComputedStyle(e); return [c.fontSize, c.fontWeight, c.color].join(' '); };
  const fg = getComputedStyle(document.body).color;
  return {
    fg,
    name: st('#aardwolf .nm a'), tagline: st('#ironhold .tg'), online: st('#aardwolf .pl'),
    kind: st('#aardwolf .kd'), uptime: st('#aardwolf .ut'), likes: st('#aardwolf .lk'),
    head: st('.head .c-nm'), headSort: st('.head .ut'), lede: st('.lede'),
    wordmark: st('.wordmark') + ' ' + getComputedStyle(document.querySelector('.wordmark')).fontFamily.split(',')[0],
    mono: getComputedStyle(document.querySelector('#aardwolf code')).fontSize,
    rowH: document.querySelector('#aardwolf').getBoundingClientRect().height,
    cv: getComputedStyle(document.querySelector('.tg')).fontFeatureSettings,
  };
})()`);
console.log('info type roles', JSON.stringify(roles));
const [fgC] = [roles.fg];
check(roles.name.startsWith('14px 500') && roles.name.endsWith(fgC), `name 14/500 --fg (${roles.name})`);
check(roles.tagline.startsWith('14px 400') && !roles.tagline.endsWith(fgC), `tagline 14/400 --fg-2 (${roles.tagline})`);
check(roles.online.startsWith('13px') && roles.online.endsWith(fgC), `online 13px --fg (${roles.online})`);
for (const k of ['kind', 'uptime', 'likes']) check(roles[k].startsWith('13px') && !roles[k].endsWith(fgC), `${k} 13px --fg-2 (${roles[k]})`);
check(roles.head.startsWith('12px 500') && roles.headSort.startsWith('12px 500'), `column headers 12/500 (${roles.head} / ${roles.headSort})`);
check(roles.lede.startsWith('14px'), `header sentence 14px (${roles.lede})`);
check(roles.wordmark.startsWith('15px 500') && roles.wordmark.includes('Geist Mono'), `wordmark mono 15/500 (${roles.wordmark})`);
check(roles.mono === '12.88px', `list commands at 0.92em (${roles.mono})`);
check(roles.rowH >= 39 && roles.rowH <= 42, `row height ~40px (${roles.rowH})`);
check(roles.cv === 'normal', `no stylistic features on UI text (cv11/ss01 were Inter-only) (${roles.cv})`);

// ---- M7: accounts ----
// Logged out (any server).
errors = [];
await load(BASE + '/about', { width: 1280 });
check((await evaluate(`document.querySelector('.nav a[href^="/login"]').getAttribute('href')`)) === '/login?return_to=%2Fabout', 'Log in comes back to the page you were on');
await load(BASE + '/submit', { width: 1280 });
check((await evaluate(`document.querySelector('h1').textContent`)) === 'Log in to submit an app', 'logged out: /submit asks you to log in');
check(await evaluate(`document.querySelectorAll('img').length === 0`), 'no images anywhere (no avatars, D33)');
check(errors.length === 0, `logged-out account pages: no console errors ${errors.join(' | ')}`);

// ---- M9: /privacy and the footer licence line, at every width, no CSP errors ----
errors = [];
for (const [width, scheme] of [[1280, 'light'], [768, 'dark'], [375, 'light'], [375, 'dark']]) {
  await load(BASE + '/privacy', { width, scheme });
  const o = await evaluate(overflowExpr);
  check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme} /privacy: no horizontal overflow ${JSON.stringify(o.off)}`);
  writeFileSync(join(OUT, `${width}-${scheme}-privacy.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: true })).data, 'base64'));
}
check((await evaluate(`document.querySelector('.foot .lic a[rel=license]')?.textContent`)) === 'CC BY 4.0', 'footer carries the CC BY 4.0 licence line');
check(errors.length === 0, `/privacy: no console or CSP errors ${errors.join(' | ')}`);

// ---- M9.7 (D40): category pages, in-place tabs with history, stats, guides ----
errors = [];
for (const path of ['/muds', '/bbs', '/apps', '/pubnix', '/stats', '/guides', '/guides/first-mud', '/guides/ssh-apps', '/a/aardwolf']) {
  for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [768, 'light'], [375, 'light'], [375, 'dark']]) {
    await load(BASE + path, { width, scheme, height: 667 });
    const o = await evaluate(overflowExpr);
    check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme} ${path}: no horizontal overflow ${JSON.stringify(o.off)}`);
    const name = path.replace(/^\//, '').replace(/\//g, '-');
    const full = path.startsWith('/guides/') || path === '/stats';
    writeFileSync(join(OUT, `${width}-${scheme}-m97-${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: full })).data, 'base64'));
    if (['/muds', '/bbs', '/apps', '/pubnix'].includes(path) && width === 375) {
      // SPEC §12.4: at least 4 full rows above the fold on a phone, category pages too.
      const rowsIn = await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].filter(e => e.getBoundingClientRect().bottom <= innerHeight).length`);
      check(rowsIn >= 4, `375x667 ${scheme} ${path}: at least 4 full rows above the fold (${rowsIn})`);
    }
  }
}
check(errors.length === 0, `M9.7 pages: no console or CSP errors ${errors.join(' | ')}`);

// In-place switching: no page load, URL/title/heading/Start here follow, Back restores.
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
await evaluate(`window.__noReload = 1`);
const catState = () => evaluate(`(() => ({
  path: location.pathname + location.search, title: document.title,
  h1: [...document.querySelectorAll('.cat:not([hidden]) .cat-h1')].map(e => e.textContent).join('|'),
  lede: !!document.querySelector('.cat:not([hidden]) .lede'),
  placeholder: document.getElementById('q').placeholder,
  picks: [...document.querySelectorAll('.picks li:not([hidden])')].map(li => li.dataset.kind),
  start: !document.querySelector('section.start')?.hidden,
  newline: !!document.querySelector('.newline') && !document.querySelector('.newline').hidden,
  kinds: [...new Set([...document.querySelectorAll('#list > li.row:not([hidden])')].map(e => e.dataset.kind))],
  same: window.__noReload === 1,
}))()`);
const home = await catState();
check(home.path === '/' && home.lede && home.h1 === '' && home.picks.length > 1, `home: lede shown, no category heading (${JSON.stringify(home)})`);
await evaluate(`document.querySelector('.tab[data-kind=mud]').click()`);
let cs = await catState();
check(cs.same && cs.path === '/muds' && cs.title === 'MUDs you can connect to right now · tty.directory' && cs.h1 === 'MUDs you can connect to right now' && !cs.lede,
  `MUD tab: in place, URL /muds, title and H1 follow (${JSON.stringify(cs)})`);
check(cs.kinds.join() === 'mud' && cs.picks.every((k) => k === 'mud') && /^Search \d+ live MUDs$/.test(cs.placeholder) && !cs.newline,
  `MUD tab: rows, Start here and search follow; New this week hidden (${JSON.stringify(cs)})`);
await evaluate(`document.querySelector('.head .sort[data-sort=uptime]').click()`);
cs = await catState();
check(cs.path === '/muds?sort=uptime', `sorting on a category keeps the path (${cs.path})`);
await evaluate(`document.querySelector('.tab[data-kind=bbs]').click()`);
cs = await catState();
check(cs.path === '/bbs?sort=uptime' && cs.kinds.join() === 'bbs', `BBS tab (${cs.path})`);
await evaluate(`history.back()`);
await sleep(300);
cs = await catState();
check(cs.same && cs.path === '/muds?sort=uptime' && cs.kinds.join() === 'mud' && cs.h1.startsWith('MUDs') && (await evaluate(`document.querySelector('.tab[data-kind=mud]').getAttribute('aria-current')`)) === 'true',
  `Back: restores MUDs in place, with its sort (${JSON.stringify(cs)})`);
check((await evaluate(`document.querySelector('input[name=sort]').value`)) === 'uptime', 'Back restores the sort control');
await evaluate(`history.back()`);
await sleep(300);
cs = await catState();
check(cs.same && cs.path === '/' && cs.lede && cs.picks.length === home.picks.length && cs.newline === home.newline, `Back again: home restored (${JSON.stringify(cs)})`);
await evaluate(`history.forward()`);
await sleep(300);
cs = await catState();
check(cs.path === '/muds?sort=uptime' && cs.h1.startsWith('MUDs'), `Forward works (${cs.path})`);
// Phones: only the first 4 Start here picks shown, recomputed per kind.
await load(BASE + '/', { width: 375, height: 667 });
const shownPicks = () => evaluate(`[...document.querySelectorAll('.picks li')].filter(li => getComputedStyle(li).display !== 'none').length`);
const homePicks = await shownPicks();
check(homePicks <= 4, `375 home: at most 4 picks shown (${homePicks})`);
await evaluate(`document.querySelector('.tab[data-kind=pubnix]').click()`);
const pubPicks = await shownPicks();
check(pubPicks >= 1 && pubPicks <= 4 && (await evaluate(`[...document.querySelectorAll('.picks li')].filter(li => getComputedStyle(li).display !== 'none').every(li => li.dataset.kind === 'pubnix')`)), `375 pubnix tab: its picks only, at most 4 (${pubPicks})`);
check(errors.length === 0, `tab switching: no console errors ${errors.join(' | ')}`);

// ---- Small phones, logged out ----
errors = [];
await narrowRun(BASE, ['/', '/muds', '/bbs', '/apps', '/pubnix', '/a/aardwolf', '/a/sdf-public-access-unix-system', '/guides', '/guides/first-mud', '/guides/ssh-apps', '/stats', '/about', '/about/connect', '/submit', '/privacy'], 'out');
await load(BASE + '/', { width: 320, height: 568 });
const termShown = () => evaluate(`getComputedStyle(document.querySelector('.term')).display !== 'none'`);
const t0 = await termShown();
await evaluate(`document.querySelector('.tab[data-kind=mud]').click()`);
const t1 = await termShown();
await evaluate(`document.querySelector('.tab[data-kind=""]').click()`);
const t2 = await termShown();
check(!t0 && t1 && !t2, `320: the terminal line follows in-place tab switches (home ${t0}, MUD ${t1}, home ${t2})`);
check(errors.length === 0, `small phones, logged out: no console errors ${errors.join(' | ')}`);

// ---- M9.8 (D42): status badges ----
errors = [];
for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [768, 'light'], [375, 'light'], [375, 'dark']]) {
  await load(BASE + '/a/aardwolf', { width, scheme, height: 900 });
  const b = await evaluate(`(async () => {
    const img = document.querySelector('.badge-preview img');
    if (!img.complete) await new Promise((r) => { img.onload = r; img.onerror = r; });
    const box = document.querySelector('.badge-preview').getBoundingClientRect();
    return { natural: [img.naturalWidth, img.naturalHeight], attr: [Number(img.getAttribute('width')), Number(img.getAttribute('height'))],
             boxH: box.height, snippets: document.querySelectorAll('.snips .cmd[role="button"]').length };
  })()`);
  check(b.natural[0] === b.attr[0] && b.natural[1] === 20 && b.attr[1] === 20 && b.boxH === 20 && b.snippets === 2,
    `${width} ${scheme} /a/aardwolf: badge preview loads at its declared ${b.attr[0]}x20 (no layout shift), 2 snippets (${JSON.stringify(b)})`);
  const o = await evaluate(overflowExpr);
  check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme} /a/aardwolf: badge section doesn't overflow ${JSON.stringify(o.off)}`);
  await evaluate(`document.querySelector('.badge').scrollIntoView({ block: 'center' })`);
  writeFileSync(join(OUT, `${width}-${scheme}-badge-section.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
// Every state side by side at 2x, as an <img> (system fonts only), on the backgrounds badges
// will mostly sit on: white, and GitHub's dark theme (#0d1117).
for (const [scheme, bg] of [['light', '#ffffff'], ['dark', '#0d1117']]) {
  await load(BASE + '/a/aardwolf', { width: 700, scheme, height: 400 });
  await send('Emulation.setDeviceMetricsOverride', { width: 700, height: 400, deviceScaleFactor: 2, mobile: false });
  const sizes = await evaluate(`(async () => {
    const box = document.createElement('div'); box.id = 'badge-grid';
    box.style.cssText = 'position:fixed;inset:0;z-index:9;padding:16px;display:flex;flex-direction:column;align-items:flex-start;gap:8px;background:${bg}';
    const slugs = ['aardwolf', 'neon-undercity', 'ssh-chat', 'level-29', 'old-gods-mush', 'nullspace', 'no-such-app'];
    const imgs = slugs.map((s) => { const i = new Image(); i.src = '/badge/' + s + '.svg'; i.style.cssText = 'display:block;height:20px;width:auto'; box.append(i); return i; });
    document.body.append(box);
    await Promise.all(imgs.map((i) => i.decode().catch(() => {})));
    return imgs.map((i) => i.naturalWidth + 'x' + i.naturalHeight);
  })()`);
  check(sizes.length === 7 && sizes.every((s) => s.endsWith('x20') && !s.startsWith('0')), `${scheme}: every badge state renders as an image (${sizes.join(' ')})`);
  writeFileSync(join(OUT, `badges-${scheme}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', clip: { x: 0, y: 0, width: 360, height: 220, scale: 1 } })).data, 'base64'));
}
check(errors.length === 0, `badges: no console or CSP errors ${errors.join(' | ')}`);

// WCAG 2.5.3 on every page with copy buttons, mouse (label hidden until hover) and touch.
errors = [];
for (const path of ['/', '/muds', '/apps', '/a/aardwolf', '/a/sdf-public-access-unix-system', '/guides/first-mud', '/guides/ssh-apps']) {
  for (const width of [1280, 375]) {
    await load(BASE + path, { width, height: 900 });
    await labelInName(`${width} ${path}`);
  }
}
// With Private connect on, the name follows the private command.
await send('Runtime.evaluate', { expression: `localStorage.setItem('ttyd.privateConnect', '1')` });
await load(BASE + '/a/sdf-public-access-unix-system', { width: 1280, height: 900 });
await labelInName('1280 private connect on /a/sdf-public-access-unix-system');
const pcName = (await copyNames()).find((x) => x.code.startsWith('ssh -o'));
check(!!pcName && pcName.name.startsWith('ssh -o PubkeyAuthentication=no'), `private connect: the button's name is the private command (${pcName && pcName.name})`);
await send('Runtime.evaluate', { expression: `localStorage.removeItem('ttyd.privateConnect')` });
check(errors.length === 0, `label-in-name run: no console errors ${errors.join(' | ')}`);

// Copy and Private connect work off the directory too (app pages, guides).
errors = [];
await send('Runtime.evaluate', { expression: `try { localStorage.removeItem('ttyd.privateConnect') } catch (e) {}` });
for (const path of ['/a/sdf-public-access-unix-system', '/guides/ssh-apps']) {
  await load(BASE + path, { width: 375, height: 900 });
  const c = await evaluate(`(() => { const el = document.querySelector('.cmd[data-copy]'); const cp = el.querySelector('.cp');
    return { role: el.getAttribute('role'), vis: getComputedStyle(cp).visibility, text: cp.textContent, live: !!document.querySelector('#announce[aria-live]') }; })()`);
  check(c.role === 'button' && c.vis === 'visible' && c.text === 'Copy' && c.live, `${path}: commands are copy buttons with a visible label (${JSON.stringify(c)})`);
}
await send('Runtime.evaluate', { expression: `localStorage.setItem('ttyd.privateConnect', '1')` });
await load(BASE + '/a/sdf-public-access-unix-system', { width: 1280 });
const pcApp = await evaluate(`document.querySelector('.connect .cmd[data-copy]').getAttribute('data-copy')`);
check(pcApp.startsWith('ssh -o PubkeyAuthentication=no'), `Private connect applies on the app page (${pcApp})`);
await send('Runtime.evaluate', { expression: `localStorage.removeItem('ttyd.privateConnect')` });
check(errors.length === 0, `copy off the directory: no console errors ${errors.join(' | ')}`);

// Logged in: needs a DB-backed server and an admin session from `ttyd dev-login <name> --admin`:
//   TTYD_CHECK_DB_URL=http://127.0.0.1:18092 TTYD_CHECK_SESSION=ttyd_session=<token> [TTYD_CHECK_LIKE_SLUG=aardwolf]
const DB = process.env.TTYD_CHECK_DB_URL;
const SESSION = process.env.TTYD_CHECK_SESSION;
const LIKE = process.env.TTYD_CHECK_LIKE_SLUG || 'aardwolf';
if (DB && SESSION) {
  errors = [];
  const noOverflow = async () => {
    const o = await evaluate(overflowExpr);
    return { ok: o.scroll <= o.client && o.off.length === 0, o };
  };
  const eq = SESSION.indexOf('=');
  await send('Network.enable');
  await send('Network.setCookie', { name: SESSION.slice(0, eq), value: SESSION.slice(eq + 1), url: DB, httpOnly: true, sameSite: 'Lax' });
  for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [768, 'light'], [375, 'light'], [375, 'dark']]) {
    await load(DB + '/submit', { width, scheme });
    const off = await noOverflow();
    check(off.ok, `${width} ${scheme} /submit: no horizontal overflow ${off.ok ? '' : JSON.stringify(off.o)}`);
    writeFileSync(join(OUT, `${width}-${scheme}-submit.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false })).data, 'base64'));
  }
  await load(DB + '/submit', { width: 1280 });
  const nav = await evaluate(`(() => ({ me: document.querySelector('.nav a[href="/me"]')?.textContent, out: !!document.querySelector('.nav form[action="/logout"] button') }))()`);
  check(nav.me?.startsWith('@') && nav.out, `header: @login and Log out (${JSON.stringify(nav)})`);
  // 0.3.9: logged in, the header is one row at every width (use a long admin login for
  // the longest case: `ttyd dev-login <39-character name> --admin`). Up to 600 px it says
  // Account, which leads to /me, where Log out is.
  for (const scheme of ['light', 'dark']) {
    for (const width of [320, 375, 414, 600, 601, 768, 1280]) {
      await load(DB + '/', { width, height: 800, scheme });
      const h = await checkHeader(`${width} ${scheme} logged in`, (items) =>
        width <= 600 ? items.join(' ') === 'Random Submit Account' : items[2]?.startsWith('@') && items[3] === 'Log out');
      if (width === 375) writeFileSync(join(OUT, `375-${scheme}-header-logged-in.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
      if (width <= 600) {
        await load(DB + '/me', { width, height: 800, scheme });
        const out = await evaluate(`(() => { const b = [...document.querySelectorAll('main form[action="/logout"] button')][0]; if (!b) return null;
          const r = b.getBoundingClientRect(); return { w: r.width, inside: r.left >= 0 && r.right <= document.documentElement.clientWidth }; })()`);
        check(out && out.w > 0 && out.inside, `${width} ${scheme}: Log out is reachable on /me (${JSON.stringify(out)}; header ${h.items.join(' | ')})`);
        await checkHeader(`${width} ${scheme} /me`, null);
      }
    }
  }
  await load(DB + '/submit', { width: 1280 });
  // Form helpers: port per protocol, key-identity box for ssh only, multi-user preset.
  const setSel = (n, v) => evaluate(`(() => { const e = document.querySelector('form.appform').elements['${n}']; e.value = '${v}'; e.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  const formState = () => evaluate(`(() => { const f = document.querySelector('form.appform'); return { port: f.elements.port.value, kid: document.getElementById('f-kid').hidden,
    yes: f.querySelector('input[name=multi_user][value=yes]').checked, no: f.querySelector('input[name=multi_user][value=no]').checked }; })()`);
  await setSel('protocol', 'telnet');
  let fs = await formState();
  check(fs.port === '23' && fs.kid === true, `telnet: port 23, no key-identity box (${JSON.stringify(fs)})`);
  await setSel('protocol', 'ssh');
  fs = await formState();
  check(fs.port === '22' && fs.kid === false, `ssh: port 22, key-identity box shown (${JSON.stringify(fs)})`);
  await setSel('kind', 'mud');
  fs = await formState();
  check(fs.yes && !fs.no, `kind mud: multi-user preset to yes (${JSON.stringify(fs)})`);
  await setSel('kind', 'app');
  fs = await formState();
  check(!fs.yes && !fs.no, `kind app: no preset, an explicit choice (${JSON.stringify(fs)})`);

  // Like on the app page, without a page load.
  await load(DB + '/a/' + LIKE, { width: 1280 });
  const likeState = () => evaluate(`(() => ({ pressed: document.querySelector('.likebtn').getAttribute('aria-pressed'), text: document.querySelector('.lkn').textContent, url: location.href }))()`);
  const l0 = await likeState();
  await evaluate(`document.querySelector('.likebtn').click()`);
  await sleep(600);
  const l1 = await likeState();
  check(l1.pressed !== l0.pressed && l1.text !== l0.text && l1.url === l0.url, `Like toggles in place (${l0.pressed} ${l0.text} -> ${l1.pressed} ${l1.text})`);
  writeFileSync(join(OUT, '1280-app-page-liked.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  await evaluate(`document.querySelector('.likebtn').click()`);
  await sleep(600);
  const l2 = await likeState();
  check(l2.pressed === l0.pressed && l2.text === l0.text, `Like again undoes it (${l2.pressed} ${l2.text})`);

  // Like inside an expanded row updates the row's Likes cell.
  await load(DB + '/#' + LIKE, { width: 1280, height: 1000 });
  await sleep(800);
  const cell0 = await evaluate(`document.getElementById(${JSON.stringify(LIKE)}).querySelector('.lk').textContent`);
  const hasBtn = await evaluate(`!!document.querySelector('#exp-${LIKE} .likebtn')`);
  check(hasBtn, 'expanded row has the Like button');
  if (hasBtn) {
    await evaluate(`document.querySelector('#exp-${LIKE} .likebtn').click()`);
    await sleep(600);
    const cell1 = await evaluate(`document.getElementById(${JSON.stringify(LIKE)}).querySelector('.lk').textContent`);
    const sr = await evaluate(`!!document.getElementById(${JSON.stringify(LIKE)}).querySelector('.lk .sr')`);
    check(cell1 !== cell0 && cell1.endsWith(' likes') && sr, `row Likes cell follows, keeping its screen-reader text (${cell0} -> ${cell1})`);
    await evaluate(`document.querySelector('#exp-${LIKE} .likebtn').click()`);
    await sleep(600);
  }

  // ---- M8: claim page, owner settings, admin (the session must be an admin:
  // `ttyd dev-login <name> --admin`; admins get the owner settings on any listing) ----
  for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [768, 'light'], [375, 'light'], [375, 'dark']]) {
    for (const [path, name] of [[`/a/${LIKE}/claim`, 'claim'], [`/a/${LIKE}/edit`, 'edit'], ['/admin', 'admin']]) {
      await load(DB + path, { width, scheme });
      const off = await noOverflow();
      check(off.ok, `${width} ${scheme} ${path}: no horizontal overflow ${off.ok ? '' : JSON.stringify(off.o)}`);
      writeFileSync(join(OUT, `${width}-${scheme}-${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: true })).data, 'base64'));
    }
  }
  await load(DB + `/a/${LIKE}/claim`, { width: 1280 });
  const claimPage = await evaluate(`(() => ({ tok: document.querySelector('code.tok')?.textContent, methods: [...document.querySelectorAll('.methods h3')].map((h) => h.textContent), verify: !!document.querySelector('form[action$="/claim"] button') }))()`);
  check(/^tty-directory-verify=[A-Za-z0-9_-]{32}$/.test(claimPage.tok || ''), `claim page shows the full token line (${claimPage.tok})`);
  check(claimPage.methods.length >= 1 && claimPage.verify, `claim page lists methods and has Verify (${claimPage.methods.join(', ')})`);
  await load(DB + `/a/${LIKE}/edit`, { width: 1280 });
  const ownerPage = await evaluate(`(() => ({ settings: !!document.getElementById('owner'), hint: [...document.querySelectorAll('h3')].some((h) => h.textContent === 'Show live player counts') }))()`);
  check(ownerPage.settings, 'edit page shows owner settings to an admin');
  console.log(`info edit page MSSP hint shown: ${ownerPage.hint} (telnet app without MSSP data only)`);
  await load(DB + '/admin', { width: 1280 });
  check((await evaluate(`document.querySelector('h1').textContent`)) === 'Admin', '/admin renders for an admin');

  for (const width of [1280, 375]) {
    await load(DB + '/me', { width });
    const off = await noOverflow();
    check((await evaluate(`document.querySelector('h1').textContent`)).startsWith('@') && off.ok, `${width} /me renders without overflow`);
    writeFileSync(join(OUT, `${width}-me.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  }
  check(errors.length === 0, `logged-in run: no console errors ${errors.join(' | ')}`);

  // Small phones, logged in (an admin, so /admin renders). TTYD_CHECK_SESSION_LONG may name
  // a second session for a 39-character login, the longest GitHub allows.
  errors = [];
  const inPaths = ['/', '/muds', '/a/' + LIKE, '/guides/ssh-apps', '/submit', '/me', '/admin', '/admin/a/' + LIKE, '/a/' + LIKE + '/edit', '/a/' + LIKE + '/claim'];
  await narrowRun(DB, inPaths, 'in');
  // WCAG 2.5.3 logged in too (the app page has the Like button next to the commands).
  for (const width of [1280, 375]) {
    await load(DB + '/a/' + LIKE, { width, height: 900 });
    await labelInName(`${width} logged in /a/${LIKE}`);
  }
  const LONG = process.env.TTYD_CHECK_SESSION_LONG;
  if (LONG) {
    const e2 = LONG.indexOf('=');
    await send('Network.setCookie', { name: LONG.slice(0, e2), value: LONG.slice(e2 + 1), url: DB, httpOnly: true, sameSite: 'Lax' });
    await narrowRun(DB, ['/', '/me', '/admin'], 'in-long');
  }
  check(errors.length === 0, `small phones, logged in: no console errors ${errors.join(' | ')}`);
} else {
  console.log('skip logged-in M7 checks (set TTYD_CHECK_DB_URL and TTYD_CHECK_SESSION)');
}

// ---- 0.3.0: the history chart (ranges, in-place swap, hover) ----
errors = [];
// No JS: the range links are real links to the app page.
await load(BASE + '/a/glasswater-shores?range=7d', { width: 1280, height: 1000, js: false });
const nojsChart = await evaluate(`(() => { const f = document.querySelector('figure[data-range-chart]');
  return { cur: f.querySelector('.ranges a[aria-current]').textContent, bars: f.querySelectorAll('rect').length, label: f.querySelector('.range-title').textContent,
    hrefs: [...f.querySelectorAll('.ranges a')].map((a) => a.getAttribute('href')) }; })()`);
check(nojsChart.cur === '7d' && nojsChart.bars === 168 && nojsChart.label === 'Players · 7 days' && nojsChart.hrefs[2] === '/a/glasswater-shores?range=30d',
  `no-JS: ?range=7d shows 7 days per hour, links are plain (${JSON.stringify(nojsChart)})`);
// With JS: in place on the app page (the URL follows), and inside an expanded row.
await load(BASE + '/a/glasswater-shores', { width: 1280, height: 1000 });
await evaluate(`window.__same = 1; document.querySelector('figure[data-range-chart] .ranges a[data-range="30d"]').click()`);
await sleep(400);
const swapped = await evaluate(`(() => { const f = document.querySelector('figure[data-range-chart]'); return { same: window.__same === 1, path: location.pathname + location.search,
  cur: f.querySelector('.ranges a[aria-current]').textContent, focus: document.activeElement.textContent, bars: f.querySelectorAll('rect').length }; })()`);
check(swapped.same && swapped.path === '/a/glasswater-shores?range=30d' && swapped.cur === '30d' && swapped.focus === '30d' && swapped.bars === 30,
  `app page: 30d swaps in place, URL and focus follow (${JSON.stringify(swapped)})`);
const plot = await evaluate(`(() => { const r = document.querySelector('figure[data-range-chart] svg.range-plot:last-of-type').getBoundingClientRect(); return { x: r.left, y: r.top + r.height / 2, w: r.width }; })()`);
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: plot.x + plot.w - 2, y: plot.y });
await sleep(60);
const readOut = await evaluate(`document.querySelector('.range-read').textContent`);
check(/^\d{4}-\d\d-\d\d · avg [\d,]+ players · [\d.]+% uptime$/.test(readOut), `hover shows the bucket under the pointer (${readOut})`);
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 5, y: 5 });
await sleep(60);
check((await evaluate(`document.querySelector('.range-read').textContent`)) === (await evaluate(`document.querySelector('.range-read').dataset.default`)), 'leaving the chart restores the label');
await load(BASE + '/#glasswater-shores', { width: 1280, height: 1000 });
await sleep(700);
await evaluate(`document.querySelector('#exp-glasswater-shores .ranges a[data-range="7d"]').click()`);
await sleep(400);
const inRow = await evaluate(`(() => ({ path: location.pathname + location.search, cur: document.querySelector('#exp-glasswater-shores .ranges a[aria-current]').textContent }))()`);
check(inRow.path === '/' && inRow.cur === '7d', `expanded row: 7d swaps in place, the list's URL stays (${JSON.stringify(inRow)})`);
// An SSH app: uptime bars only, no players line.
await load(BASE + '/a/pixelwar?range=30d', { width: 1280, height: 900 });
check(await evaluate(`!document.querySelector('figure[data-range-chart] polyline') && document.querySelector('.range-title').textContent === 'Uptime · 30 days'`), 'apps without player counts: uptime bars only');
writeFileSync(join(OUT, '1280-history-chart.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
check(errors.length === 0, `history chart: no console errors ${errors.join(' | ')}`);

// ---- 0.3.0: greeting previews on hover (instant, prefetched); a dormant listing's last one ----
errors = [];
await load(BASE + '/', { width: 1280, height: 900 });
check(!(await evaluate(`document.documentElement.innerHTML.includes('class="tp"')`)), 'no preview data in the list HTML');
// Every request from here on, by URL: hovering must not make any.
const requests = [];
const onReq = (m) => { if (m.method === 'Network.requestWillBeSent') requests.push(m.params.request.url); };
listeners.push(onReq);
await send('Network.enable');
await sleep(400); // the one prefetch after load has landed
const reqsBefore = requests.length;
const popAt = async (id) => {
  const b = await evaluate(`(() => { const r = document.querySelector('#${id} .nm').getBoundingClientRect(); return { x: r.left + 10, y: r.top + r.height / 2 }; })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: b.x, y: b.y });
};
const popState = () => evaluate(`(() => { const p = document.querySelector('.tp-pop'); const r = p.getBoundingClientRect(); const cs = getComputedStyle(p);
  const tp = p.querySelector('.tp'); const ts = tp && getComputedStyle(tp);
  return { shown: !p.hidden, only: p.children.length === 1 && !!tp && p.firstElementChild === tp, text: p.textContent.slice(0, 30),
    border: cs.borderTopWidth + ' ' + cs.borderTopStyle, bg: cs.backgroundColor, pad: cs.paddingTop, tpBg: ts && ts.backgroundColor,
    inView: r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight, opacity: cs.opacity, transition: cs.transitionDuration }; })()`);
await popAt('glasswater-shores');
const p1 = await popState();
check(p1.shown && p1.only && p1.inView && p1.opacity === '1' && p1.transition === '0s',
  `hover: the popup is there at once, no fade, the screen alone (${JSON.stringify(p1)})`);
writeFileSync(join(OUT, '1280-greeting-popup.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
check(p1.border === '0px none' && p1.bg === 'rgba(0, 0, 0, 0)' && p1.pad === '0px' && !p1.text.includes('Captured'),
  `the popup has no card, border, padding or caption (${p1.border}, ${p1.bg}, ${p1.pad})`);
await popAt('pixelwar');
check(!(await popState()).shown, 'a row without a greeting shows none');
await popAt('qsl-board');
check((await popState()).only, 'the next row with a greeting shows at once');
check(requests.length === reqsBefore, `no network request on hover (${requests.slice(reqsBefore).join(', ')})`);
check(requests.length === 0 || !requests.some((u) => u.includes('/preview')), 'no per-row preview requests at all');
await key('Escape', 'Escape', 27);
check(!(await popState()).shown, 'Esc hides it');
// Keyboard: focusing a row shows it; leaving the row (blur) hides it.
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 2, y: 2 });
await evaluate(`document.getElementById('orbital-decay').focus()`);
check((await popState()).shown, 'keyboard focus on a row shows its greeting');
await evaluate(`document.getElementById('orbital-decay').blur()`);
check(!(await popState()).shown, 'blur hides it');
listeners.splice(listeners.indexOf(onReq), 1);
// No greeting history anywhere; a dormant listing keeps its last stored greeting, dated.
await load(BASE + '/a/glasswater-shores', { width: 1280, height: 1400, js: false });
check(!(await evaluate(`document.body.textContent.includes('Greeting history')`)), 'no public greeting history');
for (const w of [375, 1280]) {
  await load(BASE + '/a/old-gods-mush', { width: w, height: 1400, js: false });
  const cap = await evaluate(`(document.querySelector('figure.tpv .tp-cap') || {}).textContent || ''`);
  check(/^Last seen \d{4}-\d{2}-\d{2}$/.test(cap), `${w} dormant: the last stored greeting, with the date last seen (${cap})`);
  check(await evaluate(`document.documentElement.scrollWidth <= document.documentElement.clientWidth`), `${w} dormant: no horizontal overflow`);
  if (w === 1280) writeFileSync(join(OUT, '1280-greeting-dormant.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  // The dormant app's chart shows it down (fixture follows the status).
  check(await evaluate(`[...document.querySelectorAll('.chart.range rect')].some((r) => r.getAttribute('class') === 'u-zero')`), `${w} dormant: the chart shows the outage`);
}
// 0.3.6: the screen alone, one cell of padding, the caption below; terminal cell metrics.
for (const scheme of ['light', 'dark']) {
  for (const w of [375, 1280]) {
    await load(BASE + '/a/glasswater-shores', { width: w, height: 1400, scheme });
    const g = await evaluate(`(async () => {
      await document.fonts.load('11px "Geist Mono"', 'M│█'); await document.fonts.ready;
      const fig = document.querySelector('figure.tpv'), tp = fig.querySelector('.tp'), cap = fig.querySelector('.tp-cap'), box = fig.querySelector('.tp-box');
      const ts = getComputedStyle(tp), bs = getComputedStyle(box), fs = parseFloat(ts.fontSize);
      const probe = document.createElement('span'); probe.textContent = '0000000000'; tp.appendChild(probe);
      const ch = probe.getBoundingClientRect().width / 10; probe.remove();
      const c = document.createElement('canvas').getContext('2d');
      const ink = (f, s) => { c.font = '100px ' + f; const t = c.measureText(s); return [t.actualBoundingBoxAscent, t.actualBoundingBoxDescent, t.fontBoundingBoxAscent, t.fontBoundingBoxDescent, t.width]; };
      return { lh: parseFloat(ts.lineHeight) / fs, fs, ls: ts.letterSpacing, pad: [ts.paddingTop, ts.paddingLeft].map(parseFloat), ch,
        tpBg: ts.backgroundColor, pageBg: getComputedStyle(document.body).backgroundColor, outline: ts.outlineStyle + ' ' + ts.borderTopStyle,
        boxBg: bs.backgroundColor, boxPad: bs.paddingTop, below: !!cap && (cap.getBoundingClientRect().top >= tp.getBoundingClientRect().bottom), cap: cap && cap.textContent,
        hasBox: [...document.fonts].some((f) => f.family.replace(/"/g, '') === 'Geist Mono' && f.unicodeRange.includes('2500') && f.status === 'loaded'),
        bar: ink('"Geist Mono"', '│'), full: ink('"Geist Mono"', '█'), mono: ink('"Geist Mono"', 'M'),
        overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth };
    })()`);
    const tag = `${w} ${scheme}`;
    check(g.boxBg === 'rgba(0, 0, 0, 0)' && g.boxPad === '0px', `${tag}: no card around the screen (${g.boxBg}, ${g.boxPad})`);
    check(Math.abs(g.pad[0] - g.ch) < 0.3 && Math.abs(g.pad[1] - g.ch) < 0.3, `${tag}: one cell of padding inside the screen (${g.pad.map((x) => x.toFixed(2))} vs ${g.ch.toFixed(2)})`);
    check(g.below && /^Captured /.test(g.cap), `${tag}: one caption line below the screen (${g.cap})`);
    // Geist Mono's cell (1.3 em), rounded down to whole pixels (no seams, strokes still join).
    check(Math.abs(g.lh * g.fs - Math.floor(1.3 * g.fs)) < 0.01 && (g.ls === 'normal' || g.ls === '0px'), `${tag}: line-height is Geist Mono's cell, whole pixels, no letter-spacing (${(g.lh * g.fs).toFixed(2)} px at ${g.fs} px, ${g.ls})`);
    // Rows tile when each box glyph is at least as tall as a row (Geist's are 1.30 em, sitting
    // 0.045 em below its ascent line, the same in every row), and they're Geist's own (same
    // advance as M). Canvas metrics are whole pixels at 100 px.
    const cell = 130;
    check(g.hasBox && g.lh <= 1.3 + 1e-6 && g.bar[0] + g.bar[1] >= cell - 1 && g.full[0] + g.full[1] >= cell - 1 && Math.abs(g.bar[4] - g.mono[4]) < 0.5,
      `${tag}: box glyphs fill the cell, so vertical lines join (cell ${cell}, │ ${g.bar.slice(0, 2)}, █ ${g.full.slice(0, 2)}, widths ${g.bar[4]}/${g.mono[4]})`);
    if (scheme === 'dark') check(g.tpBg !== g.pageBg, `${tag}: the screen stands out from the page (${g.tpBg} on ${g.pageBg})`);
    else check(g.outline === 'none none', `${tag}: no edge in light mode (${g.outline})`);
    check(!g.overflow, `${tag}: no horizontal overflow`);
    writeFileSync(join(OUT, `${w}-${scheme}-greeting-page.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  }
}
// 0.3.4: a Chinese greeting keeps its columns: every wide character (span.w) is exactly two
// mono columns, whatever font draws it.
for (const w of [375, 1280]) {
  await load(BASE + '/a/red-dust', { width: w, height: 1400, js: false });
  const m = await evaluate(`(() => {
    const tp = document.querySelector('.tp');
    if (!tp) return null;
    const probe = document.createElement('span'); probe.textContent = '0000000000'; tp.appendChild(probe);
    const ch = probe.getBoundingClientRect().width / 10; probe.remove();
    const ws = [...tp.querySelectorAll('.w')].map((s) => s.getBoundingClientRect().width);
    return { n: ws.length, ch, min: Math.min(...ws), max: Math.max(...ws), rows: tp.textContent.split('\\n').length };
  })()`);
  check(m && m.n > 40, `${w} CJK greeting: wide characters marked (${m && m.n})`);
  check(m && Math.abs(m.min - 2 * m.ch) < 0.5 && Math.abs(m.max - 2 * m.ch) < 0.5, `${w} CJK greeting: each wide character is two columns (${m && [m.min, m.max, 2 * m.ch].map((x) => x.toFixed(2))})`);
  check(await evaluate(`document.documentElement.scrollWidth <= document.documentElement.clientWidth`), `${w} CJK greeting: no horizontal overflow`);
  if (w === 1280) writeFileSync(join(OUT, '1280-cjk-greeting.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
// D48: a changed SSH host key shows in the listing's meta list, plain.
for (const w of [375, 1280]) {
  await load(BASE + '/a/chess-at-midnight', { width: w, height: 1400, js: false });
  const hk = await evaluate(`(() => { const dt = [...document.querySelectorAll('dl.meta dt')].find((d) => d.textContent === 'Host key'); return dt ? dt.nextElementSibling.textContent : ''; })()`);
  check(/^ED25519 SHA256:\S+ · changed \d{4}-\d{2}-\d{2}$/.test(hk), `${w}: host key as ssh shows it, changed, with the date (${hk})`);
  check(await evaluate(`document.documentElement.scrollWidth <= document.documentElement.clientWidth`), `${w} host key: no horizontal overflow`);
  if (w === 1280) writeFileSync(join(OUT, '1280-host-key.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
check(errors.length === 0, `greetings: no console errors ${errors.join(' | ')}`);

ws.close();
proc.kill();
await sleep(300);
try { rmSync(profile, { recursive: true, force: true }); } catch {}
console.log(failures.length ? `\n${failures.length} FAILED` : '\nall checks passed');
process.exit(failures.length ? 1 : 0);
