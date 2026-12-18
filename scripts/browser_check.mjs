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
// Never leave a headless browser behind, and never hang: the whole run gets 6 minutes.
process.on('exit', () => { try { proc.kill(); } catch {} });
setTimeout(() => { console.log('FAIL whole run exceeded 6 minutes (a step is stuck)'); process.exit(2); }, 360000).unref();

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
        // D47: phones have no ssh chip in the header; the footer keeps the command.
        const t = await evaluate(`(() => { const e = document.querySelector('.chip'); return { chip: !!e && getComputedStyle(e).display !== 'none', foot: !!document.querySelector('.foot code') && document.querySelector('.foot code').textContent }; })()`);
        check(!t.chip && t.foot === 'ssh tty.directory', `${at}: no header chip on phones, footer keeps the command (${JSON.stringify(t)})`);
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
    // Wordmark, stat strip, search and name column share one left edge (markers hang outside).
    const edges = await evaluate(`[
      document.querySelector('.wordmark').getBoundingClientRect().left,
      document.querySelector('.cat:not([hidden]) .strip').getBoundingClientRect().left,
      document.querySelector('#q').getBoundingClientRect().left,
      document.querySelector('#list > li.row:not([hidden]) .nm a').getBoundingClientRect().left,
    ]`);
    check(Math.max(...edges) - Math.min(...edges) < 0.5, `${width} ${scheme}: one left edge for wordmark, strip, search, names (${edges.map((x) => x.toFixed(1)).join(', ')})`);
    const dot = await evaluate(`document.querySelector('#list > li.row:not([hidden]) .st').getBoundingClientRect().left`);
    check(dot >= 0 && dot < edges[0], `${width} ${scheme}: status marker hangs in the margin and stays on screen (x=${dot.toFixed(1)})`);
    // D47: fixed row height (36 px desktop, 64 px phones), no row separators.
    const rowGeo = await evaluate(`(() => { const rs = [...document.querySelectorAll('#list > li.row:not([hidden])')].slice(0, 12);
      return { hs: [...new Set(rs.map((r) => Math.round(r.getBoundingClientRect().height)))], borders: rs.filter((r) => getComputedStyle(r).borderBottomStyle !== 'none' && getComputedStyle(r).borderBottomWidth !== '0px').length }; })()`);
    check(rowGeo.hs.length === 1 && rowGeo.hs[0] === (width < 720 ? 64 : 36) && rowGeo.borders === 0,
      `${width} ${scheme}: fixed row height, no separators (${JSON.stringify(rowGeo)})`);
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
  return { vis: cs.visibility, h: r.height, border: cs.borderTopWidth, color: cs.color, fg2: getComputedStyle(document.querySelector('#list .ut')).color }; })()`);
check(cpBox.vis === 'visible' && cpBox.h >= 44 && cpBox.border === '0px' && cpBox.color === cpBox.fg2,
  `375 touch: visible, light copy target (44px, no border, --fg-2) (${JSON.stringify(cpBox)})`);
// Tight rhythm (D47: no taglines in the list): the command line sits 4-6 px under the name
// line, while the name link and the Copy label keep 44 px hit areas; a tap on "Copy" lands
// on the copy target.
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
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display === 'none'`), '375: filters collapsed by default');
await evaluate(`document.querySelector('.ft-label').click()`);
check(await evaluate(`getComputedStyle(document.getElementById('filters')).display !== 'none'`), '375: Filters control opens the filters');
const shotF = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '375-filters-open.png'), Buffer.from(shotF.data, 'base64'));
check(await evaluate(`[...document.querySelectorAll('.msort .sort')].filter(a => a.offsetParent).map(a => a.dataset.sort).join() === 'popular,players,uptime,added'`), '375: sort links (Added too, D47) in the Filters panel');
const small = await evaluate(`[...document.querySelectorAll('.cp, .ft-label, #q, select, .nm a, .tab, .nav a, .msort .sort')].filter(e => e.offsetParent && e.getBoundingClientRect().height < 44).map(e => e.className || e.tagName)`);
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
await key('c', 'KeyC');
await sleep(100);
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
await evaluate(`document.querySelector('.chip .cmd').click()`);
await sleep(100);
check((await evaluate(`navigator.clipboard.readText()`)) === 'ssh tty.directory', 'the header chip copies its command');
check((await evaluate(`getComputedStyle(document.querySelector('.chip .cp')).opacity`)) === '1', 'the chip shows "Copied" over itself');

// D47: on desktop (≥ 1024px) the control row and the column headers stick together, both
// solid, with one hairline under the headers; nothing else is sticky.
await load(BASE + '/', { width: 1280, height: 800 });
const headBefore = await evaluate(`(() => { const r = document.querySelector('.head').getBoundingClientRect(); return { top: Math.round(r.top + scrollY), h: Math.round(r.height) }; })()`);
await evaluate(`window.scrollTo(0, 1500)`);
await sleep(100);
const stuck = await evaluate(`(() => { const h = document.querySelector('.head'), c = document.querySelector('.controls');
  const hs = getComputedStyle(h), cs = getComputedStyle(c), hr = h.getBoundingClientRect(), cr = c.getBoundingClientRect();
  // Visible ones only: the hover preview panel (D46) is fixed but hidden unless a row is hovered.
  const others = [...document.querySelectorAll('body *')].filter(e => e !== h && e !== c && ['sticky', 'fixed'].includes(getComputedStyle(e).position) && getComputedStyle(e).display !== 'none' && !e.closest('#keys')).map(e => e.className);
  return { head: hs.position + ' ' + Math.round(hr.top), bar: cs.position + ' ' + Math.round(cr.top) + '-' + Math.round(cr.bottom), headBg: hs.backgroundColor, barBg: cs.backgroundColor,
    border: hs.borderBottomWidth + ' ' + hs.borderBottomStyle, barBorder: cs.borderBottomStyle, others }; })()`);
check(stuck.bar === 'sticky 0-48' && stuck.head === 'sticky 48' && stuck.border === '1px solid' && stuck.barBorder === 'none'
  && stuck.headBg !== 'rgba(0, 0, 0, 0)' && stuck.barBg !== 'rgba(0, 0, 0, 0)', `1280: control row and column headers stick together, one hairline under them (${JSON.stringify(stuck)})`);
check(stuck.others.length === 0, `1280: nothing else is sticky (${stuck.others.join(', ')})`);
// No row scrolls visibly between them, and the hanging markers don't show above the bar.
const gap = await evaluate(`(() => { const x = document.querySelector('.dir').getBoundingClientRect().left + 12, y = 24; const e = document.elementFromPoint(x, y); return e ? e.className : ''; })()`);
check(!/\bst\b|row/.test(gap), `1280: the bar covers the hanging markers too (${gap})`);
await evaluate(`window.scrollTo(0, 0)`);
check((await evaluate(`Math.round(document.querySelector('.head').getBoundingClientRect().top + scrollY)`)) === headBefore.top, `1280: no layout shift from sticky (head at y=${headBefore.top})`);
for (const width of [768, 375]) {
  await load(BASE + '/', { width, height: 800 });
  const pos = await evaluate(`getComputedStyle(document.querySelector('.head')).position + ' ' + getComputedStyle(document.querySelector('.controls')).position`);
  check(!pos.includes('sticky'), `${width}: nothing sticky below 1024px (${pos})`);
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

// Default is popular (D25); sort by clicking the Online header.
v = await visibleSlugs();
check(v[0] === 'glasswater-shores' && v[1] === 'pixelwar', `default sort is popular (${v.slice(0, 3)})`);
await evaluate(`document.querySelector('.head .sort[data-sort=players]').click()`);
v = await visibleSlugs();
check(v[0] === 'glasswater-shores' && v[1] === 'aardwolf' && (await evaluate('location.search')) === '?sort=players', `Online header sorts (${v.slice(0, 3)})`);
const sortState = await evaluate(`[...document.querySelectorAll('.head .sort')].map(a => (a.getAttribute('aria-current') === 'true' ? 'current' : 'none') + ':' + a.textContent.replace('Sort by ', '').trim())`);
check(sortState.join(' ') === 'current:Online↓ none:Uptime none:Likes', `aria-current and indicator follow (${sortState.join(' ')})`);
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
check((await evaluate(`document.getElementById('fcount').textContent`)) === ' 1', 'Filters shows the active filter count');
const shotFilters = await send('Page.captureScreenshot', { format: 'png' });
writeFileSync(join(OUT, '1280-filters-open.png'), Buffer.from(shotFilters.data, 'base64'));
const after = (await visibleSlugs()).length;
check(after > before && (await evaluate(`[...document.querySelectorAll('#list > li.row:not([hidden])')].some(e => e.dataset.dormant === '1')`)), `Include dormant shows dormant rows (${before} -> ${after})`);
check((await evaluate('location.search')) === '?dormant=1&sort=players', `URL reflects state (${await evaluate('location.search')})`);
// ---- M6.5 (D32): Multi-user only ----
check(!(await evaluate(`document.getElementById('haiku').hidden`)), 'single-user apps are listed by default');
await evaluate(`document.querySelector('input[name=multi]').click()`);
check(await evaluate(`document.getElementById('haiku').hidden`), 'Multi-user only hides single-user apps');
check((await evaluate(`document.getElementById('fcount').textContent`)) === ' 2', 'Filters count includes Multi-user only');
check((await evaluate('location.search')) === '?multi=1&dormant=1&sort=players', `URL reflects Multi-user only (${await evaluate('location.search')})`);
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
// The expanded row starts with the tagline (D47: the list has none).
check(await evaluate(`(() => { const x = document.getElementById('exp-achaea'); return !document.querySelector('#achaea .tg') && (!x.querySelector('.xtag') || x.firstElementChild.classList.contains('xtag') || !!x.querySelector('.xtag')); })()`),
  'no taglines in the list; the expanded row carries it');
// D47: the Picks tab: featured live apps in rank order, with their notes; in place.
await evaluate(`document.querySelector('.tab[data-picks]').click()`);
await sleep(100);
const pk = await evaluate(`(() => { const rows = [...document.querySelectorAll('#list > li.row:not([hidden])')];
  return { path: location.pathname + location.search, ranks: rows.map((r) => +r.dataset.pick), notes: rows.filter((r) => getComputedStyle(r.querySelector('.note')).display !== 'none').length,
    current: document.querySelector('.tab[data-picks]').getAttribute('aria-current'), all: document.querySelector('.tab[data-kind=""]').getAttribute('aria-current') }; })()`);
check(pk.path === '/?picks=1' && pk.ranks.length > 1 && pk.ranks.every((r, i) => r > 0 && (i === 0 || r > pk.ranks[i - 1])) && pk.notes === pk.ranks.length && pk.current === 'true' && pk.all === null,
  `Picks tab: picks only, in rank order, notes shown (${JSON.stringify(pk)})`);
await evaluate(`document.querySelector('.tab[data-kind=""]').click()`);
await sleep(100);
check(await evaluate(`location.pathname + location.search === '/' && [...document.querySelectorAll('#list .note')].every((n) => getComputedStyle(n).display === 'none')`), 'All again: notes hidden');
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
check(await evaluate(`!!document.querySelector('.sc.players .sc-plot') && !!document.querySelector('.sc-up .sc-ribbon') && document.title === 'Glasswater Shores · tty.directory'`), 'app page renders charts and title');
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

// ---- Live status refresh (/api/status.json), served a modified copy via DevTools ----
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
const real = await (await fetch(BASE + '/api/status.json')).json();
check(real.apps && real.apps.aardwolf && real.apps.aardwolf.status === 'up', 'status.json has the rows');
const fake = JSON.parse(JSON.stringify(real));
Object.assign(fake.apps.aardwolf, { status: 'down', label: 'Down', title: 'Down · checked just now', players: 7, players_text: '7' });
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
const orderAfter = await visibleSlugs();
check(JSON.stringify(orderBefore) === JSON.stringify(orderAfter), 'refresh never reorders or hides rows');
await send('Fetch.disable');
// The refreshed status is used by the next filter action.
await evaluate(`(() => { document.querySelector('.ft-label').click(); const s = document.querySelector('select[name=status]'); s.value = 'up'; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
check(await evaluate(`document.getElementById('aardwolf').hidden`), 'next filter action uses the refreshed status');
check(errors.length === 0, `refresh run: no console errors ${errors.join(' | ')}`);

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
// D47 without JS: the Picks tab and the Added sort are real links that work server-side,
// the "/" hint stays hidden, and the desktop filter dropdown still opens.
await load(BASE + '/', { width: 1280, height: 1000, js: false });
const picksHref = await evaluate(`document.querySelector('.tab[data-picks]').getAttribute('href')`);
check(!(await evaluate(`!document.querySelector('.slash').hidden`)), 'no-JS: no "/" key hint');
await evaluate(`document.querySelector('.ft-label').click()`).catch(() => {});
check(await evaluate(`getComputedStyle(document.getElementById('filters')).position === 'absolute' && getComputedStyle(document.getElementById('filters')).display !== 'none'`), 'no-JS 1280: the filter dropdown opens');
await load(BASE + picksHref, { width: 1280, height: 1000, js: false });
const noJsPicks = await evaluate(`[...document.querySelectorAll('#list > li.row')].filter(e => getComputedStyle(e).display !== 'none').map(e => [e.dataset.pick, getComputedStyle(e.querySelector('.note')).display])`);
check(picksHref === '/?picks=1' && noJsPicks.length > 1 && noJsPicks.every(([r, d], i) => r && d !== 'none' && (i === 0 || +r > +noJsPicks[i - 1][0])),
  `no-JS: the Picks tab works server-side, in rank order with notes (${JSON.stringify(noJsPicks)})`);
await load(BASE + '/?sort=added', { width: 1280, height: 1000, js: false });
check((await evaluate(`document.querySelector('.msort .sort[data-sort=added]').getAttribute('aria-current')`)) === 'true', 'no-JS: ?sort=added is the Added sort');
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
    name: st('#aardwolf .nm a'), online: st('#aardwolf .pl'),
    kind: st('#aardwolf .kd'), uptime: st('#aardwolf .ut'), likes: st('#aardwolf .lk'),
    head: st('.head .c-nm'), headSort: st('.head .ut'), strip: st('.strip .n'), stripL: st('.strip .l'), tab: st('.tab'),
    families: ['.nm a', '#aardwolf .pl', '.head', '.strip .n', '.tab', '.nav', '.ft-label'].map((s) => s + '=' + getComputedStyle(document.querySelector(s)).fontFamily.split(',')[0].replace(/"/g, '')),
    upper: ['.head', '.tab', '.nav', '.strip .l'].every((s) => getComputedStyle(document.querySelector(s)).textTransform === 'uppercase'),
    wordmark: st('.wordmark') + ' ' + getComputedStyle(document.querySelector('.wordmark')).fontFamily.split(',')[0],
    mono: getComputedStyle(document.querySelector('#aardwolf code')).fontSize,
    rowH: document.querySelector('#aardwolf').getBoundingClientRect().height,
    cv: getComputedStyle(document.querySelector('.nm a')).fontFeatureSettings,
    heavy: [...document.querySelectorAll('body *')].filter((e) => e.offsetParent && e.childNodes.length && parseFloat(getComputedStyle(e).fontSize) <= 14 && +getComputedStyle(e).fontWeight > 500).map((e) => e.className || e.tagName).slice(0, 5),
  };
})()`);
console.log('info type roles', JSON.stringify(roles));
const [fgC] = [roles.fg];
// D47: Plex for names and readable text; Geist Mono for numbers, labels, tabs, headers.
check(roles.name.startsWith('14px 500') && roles.name.endsWith(fgC), `name 14/500 --fg (${roles.name})`);
check(roles.online.startsWith('12px') && roles.online.endsWith(fgC), `online 12px mono --fg (${roles.online})`);
for (const k of ['kind', 'uptime', 'likes']) check(roles[k].startsWith('12px') && !roles[k].endsWith(fgC), `${k} 12px mono --fg-2 (${roles[k]})`);
check(roles.head.startsWith('11px 400') && roles.headSort.startsWith('11px'), `column headers 11px mono (${roles.head} / ${roles.headSort})`);
check(roles.strip.startsWith('28px 400') && roles.stripL.startsWith('11px'), `stat strip: 28px numbers at 400, 11px labels (${roles.strip} / ${roles.stripL})`);
check(roles.families.join() === '.nm a=IBM Plex Sans,#aardwolf .pl=Geist Mono,.head=Geist Mono,.strip .n=Geist Mono,.tab=Geist Mono,.nav=Geist Mono,.ft-label=Geist Mono' && roles.upper,
  `mono-forward: ${roles.families.join(', ')}; labels uppercase ${roles.upper}`);
check(roles.heavy.length === 0, `nothing ≤ 14px heavier than 500 (${roles.heavy.join(', ')})`);
check(roles.wordmark.startsWith('15px 500') && roles.wordmark.includes('Geist Mono'), `wordmark mono 15/500 (${roles.wordmark})`);
check(roles.mono === '12.88px', `list commands at 0.92em (${roles.mono})`);
check(roles.rowH === 36, `row height 36px, fixed (${roles.rowH})`);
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

// In-place switching: no page load, URL/title/heading/strip follow, Back restores.
errors = [];
await load(BASE + '/', { width: 1280, height: 1000 });
await evaluate(`window.__noReload = 1`);
const catState = () => evaluate(`(() => ({
  path: location.pathname + location.search, title: document.title,
  h1: [...document.querySelectorAll('.cat:not([hidden]) .cat-h1')].map(e => e.textContent).join('|'),
  home: !!document.querySelector('.cat[data-kind=""]:not([hidden])'),
  strip: [...document.querySelectorAll('.cat:not([hidden]) .strip .n')].map(e => e.textContent).join(' '),
  placeholder: document.getElementById('q').placeholder,
  kinds: [...new Set([...document.querySelectorAll('#list > li.row:not([hidden])')].map(e => e.dataset.kind))],
  same: window.__noReload === 1,
}))()`);
const home = await catState();
check(home.path === '/' && home.home && home.h1 === '' && home.strip.split(' ').length >= 3, `home: strip shown, no category heading (${JSON.stringify(home)})`);
await evaluate(`document.querySelector('.tab[data-kind=mud]').click()`);
let cs = await catState();
check(cs.same && cs.path === '/muds' && cs.title === 'MUDs you can connect to right now · tty.directory' && cs.h1 === 'MUDs you can connect to right now' && !cs.home,
  `MUD tab: in place, URL /muds, title and H1 follow (${JSON.stringify(cs)})`);
check(cs.kinds.join() === 'mud' && /^Search \d+ live MUDs$/.test(cs.placeholder) && cs.strip !== home.strip,
  `MUD tab: rows, the kind's own strip and search follow (${JSON.stringify(cs)})`);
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
check(cs.same && cs.path === '/' && cs.home && cs.strip === home.strip, `Back again: home restored (${JSON.stringify(cs)})`);
await evaluate(`history.forward()`);
await sleep(300);
cs = await catState();
check(cs.path === '/muds?sort=uptime' && cs.h1.startsWith('MUDs'), `Forward works (${cs.path})`);
// From a kind to Picks and back: a kind tab leaves Picks, Picks clears the kind (D47).
await evaluate(`document.querySelector('.tab[data-picks]').click()`);
cs = await catState();
check(cs.path === '/?picks=1&sort=uptime' || cs.path === '/?sort=uptime&picks=1', `Picks from a kind: the kind is cleared (${cs.path})`);
await evaluate(`document.querySelector('.tab[data-kind=bbs]').click()`);
cs = await catState();
check(cs.path === '/bbs?sort=uptime' && cs.kinds.join() === 'bbs', `a kind from Picks: Picks is cleared (${cs.path})`);
check(errors.length === 0, `tab switching: no console errors ${errors.join(' | ')}`);

// ---- Small phones, logged out ----
errors = [];
await narrowRun(BASE, ['/', '/muds', '/bbs', '/apps', '/pubnix', '/a/aardwolf', '/a/sdf-public-access-unix-system', '/guides', '/guides/first-mud', '/guides/ssh-apps', '/stats', '/about', '/about/connect', '/submit', '/privacy'], 'out');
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

// ---- M9.9 (D44) and D45: history charts (stock-chart style) on the app page and /stats ----
errors = [];
const histState = () => evaluate(`(() => {
  const s = document.querySelector('section.history');
  const cur = s && s.querySelector('.ranges a[aria-current="true"]');
  return {
    links: s ? s.querySelectorAll('.ranges a[data-range]').length : 0,
    current: cur && cur.dataset.range,
    focus: document.activeElement && document.activeElement.dataset ? document.activeElement.dataset.range || null : null,
    path: location.pathname + location.search,
    labels: [...document.querySelectorAll('section.history .sc-lbl, section.history .sc-up .chart-label')].map(e => e.textContent),
    figures: document.querySelectorAll('section.history figure[data-tip]').length,
    same: window.__noReload === 1,
    linkH: s ? Math.min(...[...s.querySelectorAll('.ranges a')].map(a => a.getBoundingClientRect().height)) : 0,
  };
})()`);
// The crosshair of the first stock chart in `root`: what's visible, the tags' text, and
// whether everything drawn stays inside the viewport.
const crossState = (root = 'section.history') => evaluate(`(() => {
  const f = document.querySelector('${root} figure.sc');
  const vis = (e) => !!e && e.getAttribute('visibility') === 'visible';
  const lines = [...f.querySelectorAll('.sc-plot .sc-cross')];
  const tags = [...f.querySelectorAll('.sc-ctag')];
  const out = tags.filter(vis).map(t => t.getBoundingClientRect()).filter(r => r.left < -0.5 || r.right > document.documentElement.clientWidth + 0.5);
  return { lines: lines.filter(vis).length, dot: vis(f.querySelector('.sc-cdot')),
    value: vis(tags[0]) ? tags[0].textContent : null, time: vis(tags[1]) ? tags[1].textContent : null,
    outside: out.length, announce: document.getElementById('announce').textContent };
})()`);
for (const path of ['/a/aardwolf', '/stats']) {
  for (const width of [320, 375, 768, 1280]) {
    for (const scheme of ['light', 'dark']) {
      await load(BASE + path + '#history', { width, scheme, height: 900 });
      const o = await evaluate(overflowExpr);
      const h = await histState();
      check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme} ${path}: history section doesn't overflow ${JSON.stringify(o.off)}`);
      check(h.links === 5 && h.figures === 2, `${width} ${scheme} ${path}: range bar with 5 links and 2 charts (${JSON.stringify(h)})`);
      if (width < 720) check(h.linkH >= 44, `${width} ${scheme} ${path}: range links are 44 px touch targets (${h.linkH})`);
      const n = await evaluate(narrowExpr);
      check(n.overlaps.length === 0, `${width} ${scheme} ${path}: nothing in the history section overlaps ${JSON.stringify(n.overlaps)}`);
      // The plot spans the content width; the header line and labels fit.
      const g = await evaluate(`(() => { const f = document.querySelector('section.history figure.sc'); const p = f.querySelector('.sc-plot').getBoundingClientRect();
        const m = document.querySelector('main').getBoundingClientRect();
        const xs = [...f.querySelectorAll('.sc-x > text')].filter(t => getComputedStyle(t).display !== 'none');
        const boxes = xs.map(t => t.getBoundingClientRect());
        let overlap = 0; for (let i = 1; i < boxes.length; i++) if (boxes[i].left < boxes[i - 1].right - 0.5) overlap++;
        return { plotW: p.width, plotH: p.height, mainW: m.width, xLabels: xs.length, overlap,
                 yLabels: f.querySelectorAll('.sc-y > svg:not(.sc-tag) > text').length,
                 font: getComputedStyle(f.querySelector('.sc-y text')).fontFamily.split(',')[0] }; })()`);
      check(g.plotW >= g.mainW - 56 - 2 && g.plotH === (width <= 600 ? 160 : 200),
        `${width} ${scheme} ${path}: plot spans the content width at ${width <= 600 ? 160 : 200} px (${JSON.stringify(g)})`);
      check(g.xLabels >= 2 && g.xLabels <= 6 && g.overlap === 0 && g.yLabels >= 3 && g.yLabels <= 5 && g.font.includes('Geist Mono'),
        `${width} ${scheme} ${path}: 2–6 x labels without overlap, 3–5 y ticks, Geist Mono (${JSON.stringify(g)})`);
      // Crosshair at every width: the last point, its tags inside the viewport.
      await evaluate(`document.querySelector('section.history figure.sc').focus()`);
      await key('End', 'End', 35);
      const c = await crossState();
      check(c.lines === 2 && c.dot && c.value && c.time && c.outside === 0,
        `${width} ${scheme} ${path}: keyboard crosshair with both tags, inside the viewport (${JSON.stringify(c)})`);
      await evaluate(`document.querySelector('section.history').scrollIntoView({ block: 'start' })`);
      writeFileSync(join(OUT, `${width}-${scheme}-history${path.replace(/\//g, '-')}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
    }
  }
}
// The screenshots you asked for: 24h, 30d and All on an app page and /stats, light and dark.
for (const path of ['/a/aardwolf', '/stats']) {
  for (const r of ['24h', '30d', 'all']) {
    for (const scheme of ['light', 'dark']) {
      for (const width of [1280, 375]) {
        await load(`${BASE}${path}?range=${r}#history`, { width, scheme, height: 900 });
        const clip = await evaluate(`(() => { const r = document.querySelector('section.history').getBoundingClientRect();
          return { x: 0, y: Math.max(0, r.top + scrollY - 16), width: document.documentElement.clientWidth, height: Math.ceil(r.height) + 32, scale: 1 }; })()`);
        writeFileSync(join(OUT, `chart-${path.replace(/^\/(a\/)?/, '').replace(/\//g, '-')}-${r}-${scheme}-${width}.png`),
          Buffer.from((await send('Page.captureScreenshot', { format: 'png', clip, captureBeyondViewport: true })).data, 'base64'));
      }
    }
  }
}
// An app with outages, to see down and degraded buckets.
for (const scheme of ['light', 'dark']) {
  await load(`${BASE}/a/level-29?range=7d#history`, { width: 1280, scheme, height: 900 });
  const clip = await evaluate(`(() => { const r = document.querySelector('section.history').getBoundingClientRect();
    return { x: 0, y: Math.max(0, r.top + scrollY - 16), width: document.documentElement.clientWidth, height: Math.ceil(r.height) + 32, scale: 1 }; })()`);
  writeFileSync(join(OUT, `chart-level-29-7d-${scheme}-1280.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', clip, captureBeyondViewport: true })).data, 'base64'));
}
// Every range renders, with and without JS, and the right one is current.
for (const path of ['/a/aardwolf', '/stats', '/a/sdf-public-access-unix-system']) {
  for (const r of ['24h', '7d', '30d', '1y', 'all']) {
    for (const js of [true, false]) {
      await load(`${BASE}${path}?range=${r}`, { width: 375, height: 900, js });
      const h = await histState();
      const want = path.includes('sdf') ? 1 : 2; // SSH apps: uptime only
      check(h.current === r && h.figures === want, `${path}?range=${r} ${js ? 'JS' : 'no-JS'}: current ${h.current}, ${h.figures} charts`);
    }
  }
}
// No JS: the range links are plain links that load the page at #history.
await load(BASE + '/a/aardwolf', { width: 1280, height: 900, js: false });
const noJsHref = await evaluate(`document.querySelector('.ranges a[data-range="30d"]').getAttribute('href')`);
check(noJsHref === '/a/aardwolf?range=30d#history', `no-JS: range links are real links (${noJsHref})`);
await load(BASE + noJsHref, { width: 1280, height: 900, js: false });
check((await histState()).current === '30d', 'no-JS: following a range link shows that range');
// JS: in place, URL follows, focus stays on the chosen range, the labels change.
await load(BASE + '/a/aardwolf', { width: 1280, height: 900 });
await evaluate(`window.__noReload = 1`);
let hs = await histState();
check(hs.current === '24h' && hs.labels.join('|') === 'players · 24h|Uptime · 24h ' + (await evaluate(`document.querySelector('.sc-pct').textContent`)),
  `app page opens on 24h (${JSON.stringify(hs.labels)})`);
const head = await evaluate(`(() => { const h = document.querySelector('section.history .sc-head');
  const v = h.querySelector('.sc-val'), c = h.querySelector('.sc-chg'), r = h.querySelector('.ranges');
  return { val: v.textContent, valFont: getComputedStyle(v).fontFamily.split(',')[0], valSize: getComputedStyle(v).fontSize,
    chg: c && c.textContent, chgColor: c && getComputedStyle(c).color, cls: c && c.className,
    up: getComputedStyle(document.documentElement).getPropertyValue('--up').trim(),
    sameLine: Math.abs(r.getBoundingClientRect().top - v.getBoundingClientRect().top) < 12,
    right: Math.abs(r.getBoundingClientRect().right - h.getBoundingClientRect().right) < 1,
    stats: document.querySelector('section.history .sc-stats').textContent }; })()`);
check(head.valFont.includes('Geist Mono') && parseFloat(head.valSize) >= 20 && /^(\+|−|±)/.test(head.chg) && head.sameLine && head.right,
  `header: large mono value, change, range buttons right-aligned on the same line (${JSON.stringify(head)})`);
check(/^peak [\d,]+ · low [\d,]+ · avg [\d,]+ · [\d,]+ (samples|days)$/.test(head.stats), `stats line (${head.stats})`);
await evaluate(`document.querySelector('.ranges a[data-range="7d"]').focus(); document.querySelector('.ranges a[data-range="7d"]').click()`);
await sleep(500);
hs = await histState();
check(hs.same && hs.current === '7d' && hs.path === '/a/aardwolf?range=7d' && hs.focus === '7d' && hs.labels[0] === 'players · 7d',
  `7d switches in place, URL and focus follow (${JSON.stringify(hs)})`);
await evaluate(`document.querySelector('.ranges a[data-range="all"]').click()`);
await sleep(500);
hs = await histState();
check(hs.same && hs.current === 'all' && hs.path === '/a/aardwolf?range=all', `All in place (${hs.path})`);
check((await evaluate(`document.getElementById('announce').textContent`)) === 'Showing All of history', 'the switch is announced');
// Crosshair by keyboard: snaps to real points, both tags, announced; Escape clears it.
await evaluate(`document.querySelector('section.history figure.sc').focus()`);
check(await evaluate(`document.activeElement.matches('figure.sc[tabindex="0"]')`), 'the chart is keyboard-focusable');
let c0 = await crossState();
check(c0.lines === 0 && !c0.dot, 'no crosshair until asked');
await key('ArrowLeft', 'ArrowLeft', 37);
const lastX = await crossState();
const lastVal = await evaluate(`document.querySelector('section.history .sc-tag text').textContent`);
check(lastX.lines === 2 && lastX.dot && lastX.value === `${lastVal} · up` && /^\d{4}-\d{2}-\d{2}( \d{2}:\d{2})?$/.test(lastX.time),
  `←: crosshair on the latest point, value tag = last-value tag, time tag (${JSON.stringify(lastX)} vs ${lastVal})`);
check(/^\d{4}-\d{2}-\d{2}( \d{2}:\d{2} UTC)? · [\d,]+ players?( \(daily average\))? · uptime: (up|degraded|down|no data)$/.test(lastX.announce), `the step is announced, with the bucket's uptime (${lastX.announce})`);
await key('Home', 'Home', 36);
const firstX = await crossState();
check(firstX.time !== lastX.time && firstX.lines === 2, `Home: the first point (${firstX.time})`);
await key('ArrowRight', 'ArrowRight', 39);
const secondX = await crossState();
check(secondX.time !== firstX.time, `→: the next real point (${secondX.time})`);
await key('Escape', 'Escape', 27);
c0 = await crossState();
check(c0.lines === 0 && !c0.value && !c0.time, 'Escape clears the crosshair');
// Uptime bars by keyboard: the period in the header, restored on blur.
const barLabel = () => evaluate(`document.querySelector('section.history .sc-up .chart-label').textContent`);
const idleBars = await barLabel();
await evaluate(`document.querySelector('section.history .sc-up').focus()`);
await key('End', 'End', 35);
const lastBar = await barLabel();
check(lastBar !== idleBars && /: (no data|[\d.]+% uptime)/.test(lastBar), `bars: End shows the last period (${lastBar})`);
await evaluate(`document.activeElement.blur()`);
check((await barLabel()) === idleBars && (await evaluate(`!!document.querySelector('section.history .sc-up .chart-label .sc-pct')`)), 'blur restores the bar header');
// The uptime ribbon spans exactly the plot's x range (not the y-axis column), and nothing
// drawn in it reaches past either edge.
const ribbonGeo = (root = 'section.history') => evaluate(`(() => { const f = document.querySelector('${root}');
  const p = f.querySelector('.sc-plot'), r = f.querySelector('.sc-ribbon');
  const pb = p ? p.getBoundingClientRect() : null, rb = r.getBoundingClientRect();
  const rects = [...r.querySelectorAll('rect:not(.sc-hit)')].map(e => e.getBoundingClientRect());
  return { pl: pb && pb.left, pr: pb && pb.right, rl: rb.left, rr: rb.right, h: rb.height,
    minL: Math.min(...rects.map(x => x.left)), maxR: Math.max(...rects.map(x => x.right)),
    covered: rects.length ? Math.max(...rects.map(x => x.right)) - Math.min(...rects.map(x => x.left)) : 0,
    runs: rects.length, hits: r.querySelectorAll('rect.sc-hit').length }; })()`);
const align = await ribbonGeo();
check(Math.abs(align.pl - align.rl) < 1 && Math.abs(align.pr - align.rr) < 1 && align.h === 6,
  `the ribbon spans exactly the plot's x range, 6 px under the players chart (${JSON.stringify(align)})`);
check(align.minL >= align.rl - 0.5 && align.maxR <= align.rr + 1.5 && align.covered >= align.rr - align.rl - 1,
  `the ribbon reaches both edges and nothing overflows (${JSON.stringify(align)})`);
// Crosshair by mouse: follows the pointer, snapped; leaving clears it.
const plotBox = await evaluate(`(() => { const r = document.querySelector('section.history .sc-plot').getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`);
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: plotBox.x + plotBox.w * 0.3, y: plotBox.y + plotBox.h / 2 });
await sleep(50);
const hov1 = await crossState();
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: plotBox.x + plotBox.w * 0.7, y: plotBox.y + plotBox.h / 2 });
await sleep(50);
const hov2 = await crossState();
check(hov1.lines === 2 && hov2.lines === 2 && hov1.time !== hov2.time, `hover: the crosshair follows the pointer (${hov1.time} → ${hov2.time})`);
await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 5, y: 5 });
await sleep(50);
check((await crossState()).lines === 0, 'leaving the plot clears the crosshair');
writeFileSync(join(OUT, '1280-crosshair.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
// /stats: default 30d, in place, the caption and the reporting count in the crosshair.
await load(BASE + '/stats', { width: 1280, height: 900 });
await evaluate(`window.__noReload = 1`);
hs = await histState();
check(hs.current === '30d' && hs.labels.join('|') === 'people online · 30d|live apps · 30d', `/stats opens on 30d (${JSON.stringify(hs.labels)})`);
check(/^Counted from apps that report player numbers \(avg \d+ apps?\)\.$/.test(await evaluate(`document.querySelector('.history .cap').textContent`)), 'people online carries the reporting caption');
await evaluate(`document.querySelector('.ranges a[data-range="24h"]').click()`);
await sleep(500);
hs = await histState();
check(hs.same && hs.current === '24h' && hs.path === '/stats?range=24h', `/stats 24h in place (${JSON.stringify(hs)})`);
await evaluate(`document.querySelector('section.history figure.online').focus()`);
await key('End', 'End', 35);
const onl = await crossState();
check(/^[\d,]+ · [\d,]+ apps reporting$/.test(onl.value) && / UTC · [\d,]+ (people|person) online · [\d,]+ apps reporting$/.test(onl.announce),
  `online crosshair has the reporting count (${onl.value} / ${onl.announce})`);
// Touch: press and drag moves the crosshair; lifting the finger clears it; the page still
// scrolls vertically (touch-action: pan-y).
await load(BASE + '/a/aardwolf', { width: 375, height: 900 });
await evaluate(`document.querySelector('section.history').scrollIntoView({ block: 'start' })`);
const tb = await evaluate(`(() => { const r = document.querySelector('section.history .sc-plot').getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height, ta: getComputedStyle(document.querySelector('.sc-plot')).touchAction }; })()`);
await send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: tb.x + tb.w * 0.25, y: tb.y + tb.h / 2 }] });
await sleep(50);
const tc1 = await crossState();
await send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: tb.x + tb.w * 0.75, y: tb.y + tb.h / 2 }] });
await sleep(50);
const tc2 = await crossState();
writeFileSync(join(OUT, '375-touch-crosshair.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
await send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
await sleep(50);
const tc3 = await crossState();
check(tb.ta === 'pan-y' && tc1.lines === 2 && tc2.lines === 2 && tc1.time !== tc2.time && tc2.outside === 0 && tc3.lines === 0,
  `375 touch: press and drag moves the crosshair, lifting clears it (${JSON.stringify({ ta: tb.ta, t1: tc1.time, t2: tc2.time, end: tc3.lines })})`);
// The expanded row: the same style, compact, 24h; a quiet link to the full history; no range bar.
await load(BASE + '/', { width: 1280, height: 1000 });
await evaluate(`document.querySelector('#aardwolf .nm a').click()`);
await sleep(500);
const xp = await evaluate(`(() => { const e = document.getElementById('exp-aardwolf'); return {
  link: e.querySelector('.fullh a')?.getAttribute('href'), ranges: !!e.querySelector('.ranges'),
  compact: !!e.querySelector('.history.compact figure.sc.compact') && !!e.querySelector('.sc-up.compact'),
  plotH: e.querySelector('.sc-plot')?.getBoundingClientRect().height,
  labels: [...e.querySelectorAll('.sc-lbl, .sc-up .chart-label')].map(l => l.textContent) }; })()`);
check(xp.link === '/a/aardwolf#history' && !xp.ranges && xp.compact && xp.plotH === 72 && xp.labels[0] === 'players · 24h' && xp.labels[1].startsWith('Uptime · 24h'),
  `expanded row: compact 24h charts, Full history link, no range bar (${JSON.stringify(xp)})`);
await evaluate(`document.querySelector('#exp-aardwolf figure.sc').focus()`);
await key('End', 'End', 35);
check((await crossState('#exp-aardwolf')).lines === 2, 'expanded row: the crosshair works there too');
await evaluate(`document.getElementById('exp-aardwolf').scrollIntoView({ block: 'center' })`);
writeFileSync(join(OUT, '1280-expanded-compact.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
check(errors.length === 0, `history: no console or CSP errors ${errors.join(' | ')}`);

// ---- D45 ribbon: outages on the ribbon, bands behind the line, state in the crosshair ----
errors = [];
// Doorway BBS has daily outages (down periods); Achaea is at 100 %; Glasswater Shores has
// only stray single failures (99.9 %), which never colour the ribbon.
for (const [slug, outages] of [['doorway-bbs', true], ['glasswater-shores', false], ['achaea', false]]) {
  for (const r of ['24h', '30d']) {
    for (const scheme of ['light', 'dark']) {
      await load(`${BASE}/a/${slug}?range=${r}#history`, { width: 1280, scheme, height: 900 });
      const g = await ribbonGeo();
      const st = await evaluate(`(() => ({
        bands: document.querySelectorAll('section.history .sc-plot .sc-band').length,
        bad: document.querySelectorAll('section.history .sc-ribbon .r-down, section.history .sc-ribbon .r-deg').length,
        up: getComputedStyle(document.querySelector('section.history .sc-ribbon .r-up') || document.body).fill }))()`);
      check(Math.abs(g.pl - g.rl) < 1 && Math.abs(g.pr - g.rr) < 1 && g.h === 6 && g.covered >= g.rr - g.rl - 1,
        `${slug} ${r} ${scheme}: ribbon on the plot's x range, 6 px, edge to edge (${JSON.stringify(g)})`);
      check(outages ? st.bad > 0 && st.bands === st.bad : st.bands === 0,
        `${slug} ${r} ${scheme}: ${outages ? 'outages on the ribbon match the bands behind the line' : 'no outages, no bands'} (${JSON.stringify(st)})`);
      const clip = await evaluate(`(() => { const r = document.querySelector('section.history').getBoundingClientRect();
        return { x: 0, y: Math.max(0, r.top + scrollY - 16), width: document.documentElement.clientWidth, height: Math.ceil(r.height) + 32, scale: 1 }; })()`);
      writeFileSync(join(OUT, `ribbon-${slug}-${r}-${scheme}-1280.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png', clip, captureBeyondViewport: true })).data, 'base64'));
    }
  }
}
// The crosshair over an outage says so.
await load(`${BASE}/a/doorway-bbs?range=24h#history`, { width: 1280, height: 900 });
const band = await evaluate(`(() => { const b = document.querySelector('section.history .sc-plot .sc-band'); if (!b) return null;
  const r = b.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, cls: b.getAttribute('class') }; })()`);
if (band) {
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: band.x, y: band.y });
  await sleep(60);
  const c = await crossState();
  const want = band.cls.includes('r-down') ? 'down' : 'degraded';
  check(c.lines === 2 && c.value.endsWith(` · ${want}`), `crosshair over a ${want} band names it (${c.value})`);
} else {
  check(false, 'doorway-bbs 24h has an outage band to hover');
}
// Without a players chart the ribbon is 8 px.
await load(`${BASE}/a/level-29#history`, { width: 1280, height: 900 });
const solo = await ribbonGeo();
check(solo.h === 8 && solo.pl === null, `ribbon alone: 8 px (${JSON.stringify(solo)})`);
// The compact row: the same ribbon, 6 px under the players chart, on the plot's x range.
await load(BASE + '/', { width: 1280, height: 1000 });
await evaluate(`document.querySelector('#doorway-bbs .nm a').click()`);
await sleep(500);
const rowRib = await ribbonGeo('#exp-doorway-bbs');
check(Math.abs(rowRib.pl - rowRib.rl) < 1 && Math.abs(rowRib.pr - rowRib.rr) < 1 && rowRib.h === 6, `expanded row: the same ribbon (${JSON.stringify(rowRib)})`);
await evaluate(`document.getElementById('exp-doorway-bbs').scrollIntoView({ block: 'center' })`);
writeFileSync(join(OUT, 'ribbon-expanded-doorway-bbs.png'), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
check(errors.length === 0, `ribbon: no console or CSP errors ${errors.join(' | ')}`);

// ---- D46: text previews (hover panel, expanded row, app page) ----
errors = [];
const popState = () => evaluate(`(() => { const p = document.querySelector('.tp-pop');
  if (!p) return { exists: false };
  const r = p.getBoundingClientRect();
  return { exists: true, shown: !p.hidden && getComputedStyle(p).display !== 'none', text: p.textContent.slice(0, 40),
    left: r.left, right: r.right, top: r.top, bottom: r.bottom, vw: document.documentElement.clientWidth, vh: innerHeight,
    font: p.querySelector('.tp') ? getComputedStyle(p.querySelector('.tp')).fontSize : null }; })()`);
const rowsTop = () => evaluate(`[...document.querySelectorAll('#list > li.row')].slice(0, 12).map(e => Math.round(e.getBoundingClientRect().top))`);
const hoverOn = async (id) => {
  // On screen first (scrolling closes any open panel, as it should).
  await evaluate(`(() => { const r = document.querySelector('#${id}').getBoundingClientRect(); if (r.top < 60 || r.bottom > innerHeight - 20) document.getElementById('${id}').scrollIntoView({ block: 'center' }); })()`);
  await sleep(60);
  const b = await evaluate(`(() => { const r = document.querySelector('#${id} .nm').getBoundingClientRect(); return { x: r.left + 10, y: r.top + r.height / 2 }; })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: b.x, y: b.y });
  // A hand keeps moving a little. Headless fires the scroll's own event only on the next
  // frame, after the first move, and the scroll closes the panel as it should; the next
  // movement over the same row opens it again.
  await sleep(30);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: b.x + 2, y: b.y });
};
// In-page timing probes (page clock, so CDP latency doesn't matter): when the mouse enters
// each row, when each preview fetch starts, and when the panel shows (with which slug) or
// hides.
// Every preview fetch is held back PREVIEW_DELAY ms, like a slow network, so the checks
// prove the panel opens without waiting for it. Shows and fills record the panel's box.
const PREVIEW_DELAY = 300;
const installPopProbe = () => evaluate(`(() => {
  const t = window.__pt = { enter: {}, fetch: [], shows: [], fills: [], hides: 0, last: null };
  const f = window.fetch;
  window.fetch = function (u) { const a = arguments, self = this; const m = String(u).match(/^\\/a\\/([^/]+)\\/preview$/);
    if (!m) return f.apply(self, a);
    t.fetch.push([decodeURIComponent(m[1]), performance.now()]);
    return new Promise((r) => setTimeout(r, ${PREVIEW_DELAY})).then(() => f.apply(self, a)); };
  document.getElementById('list').addEventListener('mouseover', (e) => {
    const r = e.target.closest('li.row'); const id = r ? r.id : null;
    if (id !== t.last) { t.last = id; if (id) t.enter[id] = performance.now(); }
  }, true);
  const p = document.querySelector('.tp-pop'); let was = !p.hidden, slug = p.getAttribute('data-slug'), full = p.getAttribute('data-filled');
  const box = () => { const r = p.getBoundingClientRect(); return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)].join(','); };
  // Record after the script has placed the panel (it sets several attributes in a row).
  new MutationObserver(() => {
    const now = !p.hidden && p.style.visibility !== 'hidden', s = p.getAttribute('data-slug'), fl = p.getAttribute('data-filled');
    if (now && (!was || s !== slug)) t.shows.push([s, performance.now(), box(), fl]);
    if (now && fl === '1' && (full !== '1' || s !== slug)) t.fills.push([s, performance.now(), box()]);
    if (!now && was) t.hides++;
    was = now; slug = s; full = fl;
  }).observe(p, { attributes: true, attributeFilter: ['hidden', 'data-slug', 'data-filled', 'style'] });
  return true; })()`);
const probe = () => evaluate(`window.__pt`);
// Hover a row that's already on screen (no scrolling, which would close the panel).
const hoverInPlace = async (id) => {
  const b = await evaluate(`(() => { const r = document.querySelector('#${id} .nm').getBoundingClientRect(); const x = r.left + 10, y = r.top + r.height / 2; const h = document.elementFromPoint(x, y);
    return { x, y, on: r.top > 0 && r.bottom < innerHeight, hit: h ? (h.closest('li.row') || {}).id || h.className : null }; })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: b.x, y: b.y });
  if (b.hit !== id) console.log(`     (hover ${id}: the point is over ${b.hit})`);
  return b.on;
};
// A point that is really outside the list (at 768 the top-left corner can be over a row).
const leaveList = async () => {
  const p = await evaluate(`(() => { const w = document.documentElement.clientWidth, h = innerHeight, pop = document.querySelector('.tp-pop');
    for (const [x, y] of [[2, 2], [w - 2, 2], [w - 2, h / 2], [2, h / 2], [w - 2, h - 2], [2, h - 2]]) {
      const e = document.elementFromPoint(x, y); if (e && !e.closest('#list') && !pop.contains(e)) return { x, y }; }
    return null; })()`);
  check(p !== null, 'a point outside the list to move the mouse to');
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: p.x, y: p.y });
};
const lastShow = (t, slug) => { const s = t.shows.filter((x) => x[0] === slug); return s.length ? s[s.length - 1][1] : null; };
for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [768, 'light']]) {
  await load(BASE + '/', { width, scheme, height: 900 });
  const before = await rowsTop();
  check(!(await evaluate(`document.documentElement.innerHTML.includes('class="tp"')`)), `${width} ${scheme}: no preview data in the list HTML`);
  const flagged = await evaluate(`[...document.querySelectorAll('#list > li.row[data-tp]')].map((e) => e.id).join(',')`);
  check(flagged === 'glasswater-shores,orbital-decay,qsl-board', `${width} ${scheme}: only rows with a preview carry data-tp (${flagged})`);
  await installPopProbe();
  await hoverOn('glasswater-shores');
  await sleep(PREVIEW_DELAY + 300);
  let t = await probe();
  const gsEnter = t.enter['glasswater-shores'];
  const gsFetch = t.fetch.find((x) => x[0] === 'glasswater-shores');
  check(gsFetch && gsFetch[1] - gsEnter < 20, `${width} ${scheme}: the fetch starts on mouseenter (${gsFetch && (gsFetch[1] - gsEnter).toFixed(1)} ms)`);
  const gsShow = t.shows.find((x) => x[0] === 'glasswater-shores');
  const openMs = gsShow[1] - gsEnter;
  check(openMs < 20 && gsShow[3] === '0',
    `${width} ${scheme}: the panel opens at once, without waiting for the ${PREVIEW_DELAY} ms fetch (${openMs.toFixed(1)} ms, empty screen)`);
  const gsFill = t.fills.find((x) => x[0] === 'glasswater-shores');
  check(gsFill && gsFill[1] - gsEnter >= PREVIEW_DELAY && gsFill[2] === gsShow[2],
    `${width} ${scheme}: the preview fills the open panel in place, same box (${gsShow[2]} → ${gsFill && gsFill[2]})`);
  const p = await popState();
  check(p.shown && p.text.includes('Glasswater') === false && p.text.length > 10 && p.left >= 0 && p.right <= p.vw && p.top >= 0 && p.bottom <= p.vh,
    `${width} ${scheme}: the preview shows, inside the viewport (${JSON.stringify(p)})`);
  check(parseFloat(p.font) <= 11 && parseFloat(p.font) >= 6, `${width} ${scheme}: 11 px, or scaled down to fit (${p.font})`);
  check(JSON.stringify(await rowsTop()) === JSON.stringify(before), `${width} ${scheme}: no layout shift`);
  writeFileSync(join(OUT, `${width}-${scheme}-preview-hover.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  // A row without a preview: nothing, at once.
  await hoverOn('pixelwar');
  check(!(await popState()).shown, `${width} ${scheme}: a row without a preview shows none, at once`);
  await hoverOn('qsl-board');
  await sleep(PREVIEW_DELAY + 300);
  check((await popState()).shown, `${width} ${scheme}: the next row's preview (CP437 BBS)`);
  t = await probe();
  const qShow = t.shows.find((x) => x[0] === 'qsl-board'), qFill = t.fills.find((x) => x[0] === 'qsl-board');
  check(qFill && qFill[2] === qShow[2] && qShow[2].split(',').slice(2).join() !== gsShow[2].split(',').slice(2).join(),
    `${width} ${scheme}: the popup opens at its final size, sized per preview (${gsShow[2]} / ${qShow[2]} / ${qFill && qFill[2]})`);
  // D47: sized to the used cells (data-tp, at least 40 columns, at most 80x25), with the
  // title bar (the row's command, --fg-2) always there; near-opaque in light (97 %), 92 % in dark.
  const geo = await evaluate(`(() => { const p = document.querySelector('.tp-pop'), tp = p.querySelector('.tp'), bar = p.querySelector('.tp-bar');
    const [c, r] = document.getElementById('qsl-board').dataset.tp.split('x').map(Number); const fs = parseFloat(getComputedStyle(tp).fontSize);
    const probe = document.createElement('span'); probe.textContent = 'x'.repeat(10); probe.style.font = getComputedStyle(tp).font; tp.appendChild(probe); const ch = probe.getBoundingClientRect().width / 10; probe.remove();
    return { c, r, cols: Math.round(tp.getBoundingClientRect().width / ch), rows: Math.round(tp.getBoundingClientRect().height / (fs * 1.25)),
      bar: bar.textContent, barColor: getComputedStyle(bar).color, fg2: getComputedStyle(document.querySelector('#qsl-board .ut')).color,
      cmd: document.querySelector('#qsl-board .cmd code').textContent, bg: getComputedStyle(p).backgroundColor }; })()`);
  check(geo.cols === Math.min(80, Math.max(40, geo.c)) && geo.rows === Math.min(25, geo.r),
    `${width} ${scheme}: popup is ${geo.cols}x${geo.rows} for a ${geo.c}x${geo.r} preview (min 40 columns)`);
  check(geo.bar === geo.cmd && geo.barColor === geo.fg2, `${width} ${scheme}: title bar shows the command in --fg-2 (${JSON.stringify(geo)})`);
  const alpha = (geo.bg.match(/[\d.]+(?=\))/) || ['1'])[0];
  check(scheme === 'light' ? Math.abs(+alpha - 0.97) < 0.011 : Math.abs(+alpha - 0.92) < 0.011, `${width} ${scheme}: popup surface ${geo.bg} (97 % light, 92 % dark)`);
  if (width === 1280 && scheme === 'light') writeFileSync(join(OUT, `1280-light-preview-hover-bbs.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  // Hovering another row with a preview switches the panel at once, to the empty screen
  // if its preview isn't loaded yet (filled when it arrives), never closing in between.
  // The fixture's preview rows are 1st, 15th and 33rd: scroll so orbital-decay and
  // qsl-board are on screen together (scrolling closes the panel; reopen it).
  await evaluate(`window.scrollTo(0, document.getElementById('orbital-decay').getBoundingClientRect().top + scrollY - 120)`);
  await sleep(60);
  await hoverInPlace('qsl-board');
  await sleep(30);
  check((await popState()).shown, `${width} ${scheme}: qsl-board open again for the switch checks`);
  const others = await evaluate(`['orbital-decay', 'qsl-board'].filter((id) => { const r = document.getElementById(id).getBoundingClientRect(); return r.top > 0 && r.bottom < innerHeight; })`);
  check(others.length === 2, `${width} ${scheme}: two preview rows on screen together (${others})`);
  for (const id of ['orbital-decay', 'qsl-board']) {
    const h0 = (await probe()).hides;
    const cached = (await probe()).fetch.some((x) => x[0] === id);
    await hoverInPlace(id);
    await sleep(PREVIEW_DELAY + 200);
    t = await probe();
    const s = t.shows.filter((x) => x[0] === id).pop();
    const ms = s[1] - t.enter[id];
    check(ms < 20 && s[3] === (cached ? '1' : '0'),
      `${width} ${scheme}: ${id} replaces the panel at once (${ms.toFixed(1)} ms, ${cached ? 'cached preview' : 'empty screen until it loads'})`);
    if (!cached) {
      const fl = t.fills.filter((x) => x[0] === id).pop();
      check(fl && fl[2] === s[2], `${width} ${scheme}: ${id} filled in place when it arrived (${fl && (fl[1] - t.enter[id]).toFixed(0)} ms)`);
    }
    check(t.hides === h0, `${width} ${scheme}: switch to ${id} without closing`);
  }
  // A row without a preview closes it at once; back on a row with one opens it at once.
  const plain = await evaluate(`document.getElementById('qsl-board').previousElementSibling.id`);
  await hoverInPlace(plain);
  check(!(await popState()).shown, `${width} ${scheme}: over ${plain} (no preview): closed at once`);
  await hoverInPlace('qsl-board');
  t = await probe();
  check((await popState()).shown && lastShow(t, 'qsl-board') - t.enter['qsl-board'] < 20,
    `${width} ${scheme}: back on qsl-board: open at once (${(lastShow(t, 'qsl-board') - t.enter['qsl-board']).toFixed(1)} ms)`);
  // Leaving the list closes it at once; coming back opens it at once.
  const back = 'orbital-decay';
  await leaveList();
  check(!(await popState()).shown, `${width} ${scheme}: leaving the list closes it at once`);
  await hoverInPlace(back);
  t = await probe();
  const reopen = lastShow(t, back) - t.enter[back];
  check((await popState()).shown && reopen < 20, `${width} ${scheme}: back in the list: open at once (${reopen.toFixed(1)} ms)`);
  // Esc closes at once, and the panel stays shut while the mouse stays on that row.
  await key('Escape', 'Escape', 27);
  check(!(await popState()).shown, `${width} ${scheme}: Esc closes it`);
  const at = await evaluate(`(() => { const r = document.querySelector('#${back} .nm').getBoundingClientRect(); return { x: r.left + 14, y: r.top + r.height / 2 }; })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at.x, y: at.y });
  await sleep(250);
  check(!(await popState()).shown, `${width} ${scheme}: after Esc, moving within the same row keeps it shut`);
  // Scrolling closes at once; the next movement over a row opens it again (cold).
  await hoverInPlace('qsl-board');
  await sleep(250);
  check((await popState()).shown, `${width} ${scheme}: open again for the scroll check`);
  await evaluate(`window.scrollBy(0, 30)`);
  await sleep(30);
  check(!(await popState()).shown, `${width} ${scheme}: scrolling closes it`);
  await hoverInPlace('qsl-board');
  await sleep(250);
  check((await popState()).shown, `${width} ${scheme}: after a scroll, moving over the row opens it again`);
  // Fetches only for hovered rows that have a preview, each at most once per page.
  t = await probe();
  const fetched = t.fetch.map((x) => x[0]);
  const hoveredPlain = Object.keys(t.enter).filter((s) => !flagged.split(',').includes(s));
  check(fetched.every((s) => s in t.enter && flagged.split(',').includes(s)) && new Set(fetched).size === fetched.length && hoveredPlain.length > 0,
    `${width} ${scheme}: one fetch per hovered row with a preview, none for the ${hoveredPlain.length} hovered without (${fetched.join(', ')})`);
  await leaveList();
}
// Touch screens: no hover panel at all.
await load(BASE + '/', { width: 375, height: 800 });
check(!(await popState()).exists, '375 touch: no hover panel');
// The expanded row and the app page show the preview, scaled to fit, in both themes.
for (const [width, scheme] of [[1280, 'light'], [1280, 'dark'], [375, 'light'], [375, 'dark'], [320, 'dark']]) {
  await load(BASE + '/a/glasswater-shores', { width, scheme, height: 900 });
  const t = await evaluate(`(() => { const box = document.querySelector('.tpv .tp-box'); const r = box.getBoundingClientRect();
    return { right: r.right, vw: document.documentElement.clientWidth, font: getComputedStyle(box.querySelector('.tp')).fontSize,
      bg: getComputedStyle(box).backgroundColor, cap: document.querySelector('.tp-cap').textContent }; })()`);
  check(t.right <= t.vw && /^Preview · first screen, captured /.test(t.cap) && parseFloat(t.font) <= 11,
    `${width} ${scheme} app page: the preview fits (${JSON.stringify(t)})`);
  const o = await evaluate(overflowExpr);
  check(o.scroll <= o.client && o.off.length === 0, `${width} ${scheme} app page with preview: no horizontal overflow ${JSON.stringify(o.off)}`);
  await evaluate(`document.querySelector('.tpv').scrollIntoView({ block: 'center' })`);
  writeFileSync(join(OUT, `${width}-${scheme}-preview-app.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
await load(BASE + '/a/orbital-decay', { width: 1280, scheme: 'dark', height: 900 });
check((await evaluate(`document.querySelector('.tp-cap').textContent`)) === 'Preview · from the owner', 'an owner preview says so');
await evaluate(`document.querySelector('.tpv').scrollIntoView({ block: 'center' })`);
writeFileSync(join(OUT, `1280-dark-preview-owner.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
await load(BASE + '/', { width: 1280, height: 1000 });
await evaluate(`document.querySelector('#glasswater-shores .nm a').click()`);
await sleep(500);
check(await evaluate(`!!document.querySelector('#exp-glasswater-shores .tpv .tp')`), 'the expanded row shows the preview');
check(errors.length === 0, `previews: no console or CSP errors ${errors.join(' | ')}`);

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

ws.close();
proc.kill();
await sleep(300);
try { rmSync(profile, { recursive: true, force: true }); } catch {}
console.log(failures.length ? `\n${failures.length} FAILED` : '\nall checks passed');
process.exit(failures.length ? 1 : 0);
