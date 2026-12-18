// tty.directory: one small vanilla script (SPEC §12.8). No frameworks, no inline code.
//
// The server renders every row in the requested order and hides non-matching ones. This
// script only shows/hides and reorders those same rows, using data attributes the server
// computed (data-q haystack, data-o ranks per sort). The pure core below is also loaded by
// tests/client_parity.rs under Node to prove it agrees with the server.
(function () {
  'use strict';

  var MAX_QUERY = 100;
  var FIELDS = ['kind', 'protocol', 'access', 'status'];

  // ---- Pure core (no DOM) ------------------------------------------------------------

  function rowFromData(d) {
    return {
      slug: d.slug,
      q: d.q || '',
      kind: d.kind,
      protocol: d.protocol,
      access: d.access,
      status: d.status,
      dormant: d.dormant === '1',
      multi: d.m !== '0',
      o: String(d.o || '').split(' ').map(Number),
      pick: d.pick ? Number(d.pick) : 0 // D47: rank in the Picks tab, 0 = not a pick
    };
  }

  // Same steps as Query::from_pairs: NFC, collapse whitespace, cap length.
  function cleanQuery(q) {
    var s = String(q || '').normalize('NFC').trim().split(/\s+/).join(' ');
    return Array.from(s).slice(0, MAX_QUERY).join('');
  }

  function tokensOf(q) {
    return cleanQuery(q).toLowerCase().split(' ').filter(Boolean);
  }

  // `allowed`: {kind: [...], protocol: [...], access: [...], status: [...], sort: [...]}.
  // Unknown values are ignored, like the server. Last value wins for repeated keys.
  function parseParams(search, allowed) {
    var sp = new URLSearchParams(search);
    var last = function (k) {
      var all = sp.getAll(k);
      return all.length ? all[all.length - 1] : '';
    };
    var p = { q: cleanQuery(last('q')), multi: last('multi') === '1', dormant: last('dormant') === '1' };
    FIELDS.forEach(function (f) {
      var v = last(f);
      // `?kind=ssh-app` (before M9.6) means `app`, as on the server (D38).
      if (f === 'kind' && v === 'ssh-app') v = 'app';
      p[f] = allowed[f].indexOf(v) >= 0 ? v : '';
    });
    var s = last('sort');
    // `newest` is the old name of `added` (D47), as on the server.
    if (s === 'newest') s = 'added';
    p.sort = allowed.sort.indexOf(s) >= 0 ? s : allowed.sort[0];
    // The Picks tab (D47); a kind wins, as on the server.
    p.picks = last('picks') === '1' && !p.kind;
    return p;
  }

  function matches(r, p, tokens) {
    if (r.dormant && !p.dormant) return false;
    if (p.multi && !r.multi) return false;
    if (p.picks && !r.pick) return false;
    for (var i = 0; i < FIELDS.length; i++) {
      var f = FIELDS[i];
      if (p[f] && r[f] !== p[f]) return false;
    }
    for (var j = 0; j < tokens.length; j++) {
      if (r.q.indexOf(tokens[j]) < 0) return false;
    }
    return true;
  }

  // Returns rows in `p.sort` order, each with `visible`. `sorts` lists the data-o order.
  // The Picks tab puts picks first by rank, the rest keeping the sort order (order_for).
  function apply(rows, p, sorts) {
    var si = Math.max(0, sorts.indexOf(p.sort));
    var tokens = tokensOf(p.q);
    var rank = function (r) { return p.picks && r.pick ? r.pick : Infinity; };
    return rows
      .slice()
      .sort(function (a, b) {
        var ra = rank(a), rb = rank(b);
        if (ra !== rb) return ra < rb ? -1 : 1;
        return a.o[si] - b.o[si];
      })
      .map(function (r) { return { row: r, visible: matches(r, p, tokens) }; });
  }

  // Query string with defaults omitted (mirrors Query::to_query_string).
  function serialize(p, defaultSort) {
    var sp = new URLSearchParams();
    if (p.q) sp.append('q', p.q);
    FIELDS.forEach(function (f) { if (p[f]) sp.append(f, p[f]); });
    if (p.multi) sp.append('multi', '1');
    if (p.dormant) sp.append('dormant', '1');
    if (p.sort !== defaultSort) sp.append('sort', p.sort);
    if (p.picks) sp.append('picks', '1');
    return sp.toString();
  }

  // `paths` maps a kind to its category page (D40), e.g. {mud: '/muds'}. Mirrors
  // Query::href: a kind with a page goes in the path, everything else in the query string.
  function hrefFor(p, defaultSort, paths) {
    var path = p.kind && paths[p.kind];
    if (path) {
      var o = {};
      Object.keys(p).forEach(function (k) { o[k] = p[k]; });
      o.kind = '';
      var rest = serialize(o, defaultSort);
      return rest ? path + '?' + rest : path;
    }
    var qs = serialize(p, defaultSort);
    return qs ? '/?' + qs : '/';
  }

  // The kind a category path stands for, or '' (the home page and anything else).
  function kindFromPath(pathname, paths) {
    var ks = Object.keys(paths);
    for (var i = 0; i < ks.length; i++) {
      if (paths[ks[i]] === pathname) return ks[i];
    }
    return '';
  }

  // Parameters for a location: the query string, with the kind taken from a category path.
  function paramsFor(pathname, search, allowed, paths) {
    var p = parseParams(search, allowed);
    var k = kindFromPath(pathname, paths);
    if (k) { p.kind = k; p.picks = false; }
    return p;
  }

  var api = {
    rowFromData: rowFromData,
    parseParams: parseParams,
    apply: apply,
    tokensOf: tokensOf,
    serialize: serialize,
    hrefFor: hrefFor,
    kindFromPath: kindFromPath,
    paramsFor: paramsFor
  };
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
    return;
  }

  // ---- Every page: Like, submission status, the submit form (M7) -------------------

  function likesText(n) {
    if (n === 0) return 'No likes yet';
    return n === 1 ? '1 like' : Number(n).toLocaleString('en-US') + ' likes';
  }

  // Like without a page load (D33: expanded row and app page). Without JS the form posts
  // and the server redirects back. One listener covers fragments inserted later.
  document.addEventListener('submit', function (e) {
    var f = e.target;
    if (!f.classList || !f.classList.contains('like')) return;
    e.preventDefault();
    var btn = f.querySelector('button');
    var box = f.parentNode;
    var label = box.querySelector('.lkn');
    btn.disabled = true;
    fetch(f.action, {
      method: 'POST',
      body: new URLSearchParams(new FormData(f)),
      headers: { Accept: 'application/json' },
      credentials: 'same-origin'
    })
      .then(function (r) { return r.json().then(function (j) { return { ok: r.ok, j: j }; }); })
      .then(function (x) {
        btn.disabled = false;
        if (!x.ok) {
          if (label) label.textContent = x.j.error || 'That didn’t work.';
          return;
        }
        btn.setAttribute('aria-pressed', x.j.liked ? 'true' : 'false');
        btn.textContent = x.j.liked ? 'Liked' : 'Like';
        if (label) label.textContent = likesText(x.j.count);
        // Keep the list row's Likes cell in step.
        var slug = decodeURIComponent(f.getAttribute('action').split('/')[2] || '');
        var row = slug && document.getElementById(slug);
        var cell = row && row.querySelector('.lk');
        // The visible number is empty at zero; the screen-reader text says so.
        if (cell) {
          var num = cell.querySelector('.lkc');
          var sr = cell.querySelector('.sr');
          if (num) num.textContent = x.j.count > 0 ? String(x.j.count) : '';
          if (sr) sr.textContent = x.j.count > 0 ? ' likes' : 'No likes';
        }
      })
      .catch(function () { btn.disabled = false; f.submit(); });
  });

  // Submission status (§8): poll every 5 s while verifying; reload when something changed.
  var vstatus = document.getElementById('vstatus');
  if (vstatus && vstatus.getAttribute('data-state') === 'verifying') {
    var vid = vstatus.getAttribute('data-app');
    var seen = vstatus.getAttribute('data-state') + '/' + vstatus.getAttribute('data-checks');
    var poll = setInterval(function () {
      fetch('/submissions/' + vid + '/status', { credentials: 'same-origin', cache: 'no-store' })
        .then(function (r) { return r.ok ? r.json() : null; })
        .then(function (j) {
          if (!j) return;
          if (j.state + '/' + j.checks !== seen) { clearInterval(poll); location.reload(); }
        })
        .catch(function () {});
    }, 5000);
  }

  // The submit/edit form: prefill the port per protocol, show the key-identity box for ssh
  // only, and preset "multi-user: yes" for kinds that are multi-user by default (D32).
  // Only the submit/edit form has these fields; other forms reuse .appform for its layout
  // (the admin Feature form), and must not stop the rest of this script.
  var appform = document.querySelector('form.appform');
  if (appform && appform.elements.protocol && appform.elements.kind && appform.elements.multi_user) {
    var DEFAULT_PORT = { ssh: '22', telnet: '23', 'telnet+tls': '992' };
    var protocol = appform.elements.protocol;
    var port = appform.elements.port;
    var kind = appform.elements.kind;
    var kid = document.getElementById('f-kid');
    var multiTouched = Array.prototype.some.call(appform.elements.multi_user, function (r) { return r.checked; });
    var syncProtocol = function (fromChange) {
      var d = DEFAULT_PORT[protocol.value];
      var isDefault = port.value === '' || Object.keys(DEFAULT_PORT).some(function (k) { return DEFAULT_PORT[k] === port.value; });
      if (d && (isDefault || !fromChange && port.value === '')) port.value = d;
      // Raw TCP has no usual port (D38): clear one left over from another protocol.
      if (protocol.value === 'tcp' && fromChange && isDefault) port.value = '';
      if (kid) kid.hidden = protocol.value !== '' && protocol.value !== 'ssh';
    };
    var syncKind = function () {
      if (multiTouched) return;
      var yes = appform.querySelector('input[name=multi_user][value=yes]');
      var no = appform.querySelector('input[name=multi_user][value=no]');
      var multi = ['mud', 'bbs', 'pubnix'].indexOf(kind.value) >= 0;
      yes.checked = multi;
      // Raw TCP apps default to single-user (D38).
      no.checked = !multi && protocol.value === 'tcp';
    };
    protocol.addEventListener('change', function () { syncProtocol(true); syncKind(); });
    kind.addEventListener('change', syncKind);
    Array.prototype.forEach.call(appform.elements.multi_user, function (r) {
      r.addEventListener('change', function () { multiTouched = true; });
    });
    syncProtocol(false);
    syncKind();
  }

  // ---- Every page: Copy (app pages and guides have commands too) ----------------------

  // Screen-reader announcements. The directory renders one; other pages get it here.
  var announce = document.getElementById('announce');
  if (!announce) {
    announce = document.createElement('p');
    announce.id = 'announce';
    announce.className = 'sr';
    announce.setAttribute('aria-live', 'polite');
    document.body.appendChild(announce);
  }

  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      return navigator.clipboard.writeText(text);
    }
    return new Promise(function (resolve, reject) {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.className = 'sr';
      document.body.appendChild(ta);
      ta.select();
      var ok = false;
      try { ok = document.execCommand('copy'); } catch (err) { ok = false; }
      document.body.removeChild(ta);
      if (ok) resolve(); else reject(new Error('copy failed'));
    });
  }

  // `el` is a .cmd element: the command text (plus its "Copy" label) is the control.
  function copyFrom(el) {
    var label = el.querySelector('.cp');
    var text = el.getAttribute('data-copy');
    var show = function (msg) {
      label.textContent = msg;
      el.classList.add('done');
      announce.textContent = msg === 'Copied' ? 'Copied: ' + text : 'Copy failed';
      clearTimeout(el._t);
      el._t = setTimeout(function () { label.textContent = 'Copy'; el.classList.remove('done'); }, 1200);
    };
    copyText(text).then(function () { show('Copied'); }, function () { show('Failed'); });
  }

  // Without JS commands are plain selectable text; with JS they become buttons. No
  // aria-label: the name is the visible text, "<command> Copy" (WCAG 2.5.3, label in name).
  Array.prototype.forEach.call(document.querySelectorAll('.cmd[data-copy]'), function (el) {
    el.setAttribute('role', 'button');
    el.setAttribute('tabindex', '0');
    el.removeAttribute('title');
    el.querySelector('.cp').hidden = false;
  });
  document.addEventListener('click', function (e) {
    var el = e.target.closest && e.target.closest('.cmd[role="button"]');
    if (el) copyFrom(el);
  });
  document.addEventListener('keydown', function (e) {
    var el = e.target.closest && e.target.closest('.cmd[role="button"]');
    if (el && (e.key === 'Enter' || e.key === ' ')) {
      e.preventDefault();
      copyFrom(el);
    }
  });

  // ---- Every page: Private connect applied (SPEC §11) ---------------------------------
  // Stored only in localStorage. The server renders both command forms; this only
  // switches what is shown and copied. Apps that use the key as identity have no private
  // form and show a short note instead (CSS: .private .kid). The toggle is on the directory.

  var PC_KEY = 'ttyd.privateConnect';

  function readPc() {
    try { return window.localStorage.getItem(PC_KEY) === '1'; } catch (err) { return false; }
  }
  function writePc(on) {
    try { window.localStorage.setItem(PC_KEY, on ? '1' : '0'); } catch (err) { /* private mode etc. */ }
  }
  function applyPc(on) {
    document.documentElement.classList.toggle('private', on);
    Array.prototype.forEach.call(document.querySelectorAll('.cmd[data-private]'), function (el) {
      if (!el.hasAttribute('data-plain')) el.setAttribute('data-plain', el.getAttribute('data-copy'));
      var cmd = on ? el.getAttribute('data-private') : el.getAttribute('data-plain');
      el.setAttribute('data-copy', cmd);
      // The accessible name follows the visible command (no aria-label to keep in step).
      el.querySelector('code').textContent = cmd;
    });
  }
  applyPc(readPc());

  // ---- History charts (D44): app pages and /stats --------------------------------------
  // The charts are server-rendered SVG. This adds a readout (hover, or focus the chart and
  // use ←/→, Home, End) that replaces the chart's label and marks the point, and switches
  // ranges in place by fetching the server-rendered section. Without the script the range
  // links load the page and the hidden tables carry the values.

  var SVG_NS = 'http://www.w3.org/2000/svg';

  function pad2(n) { return n < 10 ? '0' + n : String(n); }
  function ymdOf(t) {
    var d = new Date(t * 1000);
    return d.getUTCFullYear() + '-' + pad2(d.getUTCMonth() + 1) + '-' + pad2(d.getUTCDate());
  }
  function stampOf(t) {
    var d = new Date(t * 1000);
    return ymdOf(t) + ' ' + pad2(d.getUTCHours()) + ':' + pad2(d.getUTCMinutes()) + ' UTC';
  }
  function num(n) { return Number(n).toLocaleString('en-US'); }

  // "2026-12-17 14:00 UTC · 212 players", "2026-12-13 · 1,284 people online (daily average) · 23 apps reporting".
  function pointText(fig, p) {
    var daily = fig.getAttribute('data-res') === 'daily';
    var unit = p[1] === 1 ? fig.getAttribute('data-one') : fig.getAttribute('data-many');
    var s = (daily ? ymdOf(p[0]) : stampOf(p[0])) + ' · ' + num(p[1]) + ' ' + unit + (daily ? ' (daily average)' : '');
    var n = fig.getAttribute('data-n');
    if (n && p.length > 2) s += ' · ' + num(p[2]) + ' ' + n;
    return s;
  }

  function svgEl(name, attrs, parent) {
    var e = document.createElementNS(SVG_NS, name);
    Object.keys(attrs).forEach(function (k) { e.setAttribute(k, attrs[k]); });
    parent.appendChild(e);
    return e;
  }
  function pctOf(f) { return (Math.min(1, Math.max(0, f)) * 100).toFixed(3) + '%'; }

  // A filled label (D45): a nested <svg> placed in percent, a rect sized to its text.
  function makeTag(parent) {
    var g = svgEl('svg', { 'class': 'sc-ctag', overflow: 'visible', visibility: 'hidden' }, parent);
    return { g: g, r: svgEl('rect', { y: '-8', height: '16' }, g), t: svgEl('text', { y: '4' }, g) };
  }
  // `side`: 'right' or 'left' of x (with a gap), or 'center'.
  function placeTag(tag, text, x, y, side) {
    tag.t.textContent = text;
    var w = Math.ceil(tag.t.getComputedTextLength()) + 10;
    var left = side === 'left' ? -w - 8 : side === 'center' ? -w / 2 : 8;
    tag.g.setAttribute('x', x);
    tag.g.setAttribute('y', y);
    tag.r.setAttribute('x', String(left));
    tag.r.setAttribute('width', String(w));
    tag.t.setAttribute('x', String(left + 5));
    tag.g.setAttribute('visibility', 'visible');
  }

  // Steps through `n` items with the keys; `show(i)` / `hide()` draw.
  function chartKeys(fig, n, state, show, hide) {
    fig.addEventListener('keydown', function (e) {
      var next = null;
      if (e.key === 'ArrowRight') next = state.cur < 0 ? n - 1 : state.cur + 1;
      else if (e.key === 'ArrowLeft') next = state.cur < 0 ? n - 1 : state.cur - 1;
      else if (e.key === 'Home') next = 0;
      else if (e.key === 'End') next = n - 1;
      else if (e.key === 'Escape' && state.cur >= 0) { e.preventDefault(); e.stopPropagation(); hide(); return; }
      if (next === null) return;
      e.preventDefault();
      show(Math.max(0, Math.min(n - 1, next)), true);
    });
    fig.addEventListener('blur', hide);
  }

  function nearestIndex(items, frac) {
    var best = 0;
    for (var i = 1; i < items.length; i++) {
      if (Math.abs(items[i].fx - frac) < Math.abs(items[best].fx - frac)) best = i;
    }
    return best;
  }

  // The crosshair (D45): dotted vertical and horizontal lines snapped to a real point, the
  // time in a filled tag on the x axis, the value in a tag beside the point. Mouse: hover.
  // Touch and pen: press and drag (the plot keeps vertical scrolling, touch-action: pan-y).
  // Keyboard: focus the chart, ←/→, Home, End; Escape or leaving clears it.
  function setupStock(fig) {
    var raw = fig.getAttribute('data-pts');
    var plot = fig.querySelector('.sc-plot');
    var xax = fig.querySelector('.sc-x');
    if (!raw || !plot || !xax) return;
    var start = Number(fig.getAttribute('data-start'));
    var span = Math.max(1, Number(fig.getAttribute('data-end')) - start);
    var lo = Number(fig.getAttribute('data-lo'));
    var hi = Number(fig.getAttribute('data-hi'));
    var daily = fig.getAttribute('data-res') === 'daily';
    var nLabel = fig.getAttribute('data-n');
    // The uptime bucket each point falls in (D45 ribbon): `start,end,state` per bucket.
    var UP_WORDS = { u: 'up', g: 'degraded', d: 'down', n: 'no data' };
    var buckets = (fig.getAttribute('data-up') || '').split(';').filter(Boolean).map(function (s) {
      var b = s.split(',');
      return { a: Number(b[0]), z: Number(b[1]), w: UP_WORDS[b[2]] || '' };
    });
    var upAt = function (t) {
      for (var i = 0; i < buckets.length; i++) {
        if (t >= buckets[i].a && (t < buckets[i].z || i === buckets.length - 1)) return buckets[i].w;
      }
      return '';
    };
    var items = raw.split(';').map(function (s) {
      var p = s.split(',').map(Number);
      var up = buckets.length ? upAt(p[0]) : '';
      return { fx: (p[0] - start) / span, fy: (hi - p[1]) / Math.max(1e-9, hi - lo), p: p, up: up,
        text: pointText(fig, p) + (up ? ' · uptime: ' + up : '') };
    });
    fig.setAttribute('tabindex', '0');
    var vline = svgEl('line', { 'class': 'sc-cross', y1: '0', y2: '100%', visibility: 'hidden' }, plot);
    var hline = svgEl('line', { 'class': 'sc-cross', x1: '0', x2: '100%', visibility: 'hidden' }, plot);
    var dot = svgEl('circle', { 'class': 'sc-cdot', r: '3', visibility: 'hidden' }, plot);
    var vtag = makeTag(plot);
    var ttag = makeTag(xax);
    var state = { cur: -1 };
    var dragging = false;
    function show(i, speak) {
      state.cur = i;
      var it = items[i];
      var x = pctOf(it.fx), y = pctOf(it.fy);
      vline.setAttribute('x1', x); vline.setAttribute('x2', x);
      hline.setAttribute('y1', y); hline.setAttribute('y2', y);
      dot.setAttribute('cx', x); dot.setAttribute('cy', y);
      [vline, hline, dot].forEach(function (e) { e.setAttribute('visibility', 'visible'); });
      var value = num(it.p[1]) + (nLabel && it.p.length > 2 ? ' · ' + num(it.p[2]) + ' ' + nLabel : '') + (it.up ? ' · ' + it.up : '');
      placeTag(vtag, value, x, y, it.fx > 0.6 ? 'left' : 'right');
      var when = daily ? ymdOf(it.p[0]) : stampOf(it.p[0]).replace(' UTC', '');
      placeTag(ttag, when, x, '9', it.fx < 0.12 ? 'right' : it.fx > 0.88 ? 'left' : 'center');
      if (speak) announce.textContent = it.text;
    }
    function hide() {
      state.cur = -1;
      [vline, hline, dot, vtag.g, ttag.g].forEach(function (e) { e.setAttribute('visibility', 'hidden'); });
    }
    function at(e) {
      var r = plot.getBoundingClientRect();
      return nearestIndex(items, (e.clientX - r.left) / Math.max(1, r.width));
    }
    plot.addEventListener('pointerdown', function (e) {
      if (e.pointerType === 'mouse') return;
      dragging = true;
      try { plot.setPointerCapture(e.pointerId); } catch (err) { /* not capturable */ }
      show(at(e), false);
    });
    plot.addEventListener('pointermove', function (e) {
      if (e.pointerType === 'mouse' || dragging) show(at(e), false);
    });
    ['pointerup', 'pointercancel'].forEach(function (t) {
      plot.addEventListener(t, function () { if (dragging) { dragging = false; hide(); } });
    });
    plot.addEventListener('pointerleave', function (e) {
      if (e.pointerType === 'mouse' && document.activeElement !== fig) hide();
    });
    chartKeys(fig, items.length, state, show, hide);
  }

  // The uptime ribbon: hover or the keys show a bucket's period and uptime in place of the
  // header (each bucket has an invisible rect with its title).
  function setupBars(fig) {
    var label = fig.querySelector('.chart-label');
    var svg = fig.querySelector('.sc-ribbon');
    if (!label || !svg) return;
    var items = Array.prototype.map.call(svg.querySelectorAll('rect.sc-hit'), function (r) {
      var t = r.querySelector('title');
      return { fx: (parseFloat(r.getAttribute('x')) + parseFloat(r.getAttribute('width')) / 2) / 100, text: t ? t.textContent : '' };
    });
    if (!items.length) return;
    fig.setAttribute('tabindex', '0');
    var idle = Array.prototype.map.call(label.childNodes, function (n) { return n.cloneNode(true); });
    var mark = svgEl('line', { 'class': 'sc-cross', y1: '0', y2: '100%', visibility: 'hidden' }, svg);
    var state = { cur: -1 };
    function show(i, speak) {
      state.cur = i;
      var x = pctOf(items[i].fx);
      mark.setAttribute('x1', x); mark.setAttribute('x2', x);
      mark.setAttribute('visibility', 'visible');
      label.textContent = items[i].text;
      if (speak) announce.textContent = items[i].text;
    }
    function hide() {
      state.cur = -1;
      mark.setAttribute('visibility', 'hidden');
      label.replaceChildren.apply(label, idle.map(function (n) { return n.cloneNode(true); }));
    }
    function at(e) {
      var r = svg.getBoundingClientRect();
      return nearestIndex(items, (e.clientX - r.left) / Math.max(1, r.width));
    }
    svg.addEventListener('pointermove', function (e) { show(at(e), false); });
    svg.addEventListener('pointerleave', function () { if (document.activeElement !== fig) hide(); });
    chartKeys(fig, items.length, state, show, hide);
  }

  function setupCharts(root) {
    Array.prototype.forEach.call(root.querySelectorAll('figure[data-tip]'), function (fig) {
      if (fig.getAttribute('data-ready')) return;
      fig.setAttribute('data-ready', '1');
      if (fig.getAttribute('data-tip') === 'stock') setupStock(fig); else setupBars(fig);
    });
  }
  setupCharts(document);

  // Range links: load the section for that range in place, keep the URL in step (so it can
  // be shared and reloads show the same range), and keep focus on the chosen range.
  document.addEventListener('click', function (e) {
    var a = e.target.closest && e.target.closest('.ranges a[data-range]');
    if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    var sec = a.closest('section.history');
    var url = sec && sec.getAttribute('data-charts');
    if (!url || !window.fetch) return;
    e.preventDefault();
    var range = a.getAttribute('data-range');
    var href = a.getAttribute('href').split('#')[0];
    sec.setAttribute('aria-busy', 'true');
    fetch(url + '?range=' + encodeURIComponent(range), { cache: 'no-store' })
      .then(function (res) { if (!res.ok) throw new Error(res.status); return res.text(); })
      .then(function (html) {
        // Server-rendered, escaped HTML from our own origin (no scripts; CSP applies).
        var tpl = document.createElement('template');
        tpl.innerHTML = html;
        var fresh = tpl.content.querySelector('section.history');
        if (!fresh) throw new Error('no history section');
        sec.parentNode.replaceChild(fresh, sec);
        setupCharts(fresh);
        history.replaceState(null, '', href + location.hash);
        var link = fresh.querySelector('.ranges a[data-range="' + range + '"]');
        if (link) link.focus();
        announce.textContent = 'Showing ' + a.textContent + ' of history';
      })
      .catch(function () { location.href = a.getAttribute('href'); });
  });

  // ---- DOM ---------------------------------------------------------------------------

  var form = document.getElementById('controls');
  var list = document.getElementById('list');
  if (!form || !list) return;

  var search = document.getElementById('q');
  var empty = document.getElementById('empty');
  var count = document.getElementById('count');
  var announce = document.getElementById('announce');
  var fcount = document.getElementById('fcount');
  var keys = document.getElementById('keys');
  var sorts = list.getAttribute('data-sorts').split(' ');
  var tabs = Array.prototype.slice.call(document.querySelectorAll('.tab[data-kind]'));
  var sortLinks = Array.prototype.slice.call(document.querySelectorAll('.sort[data-sort]'));

  // Allowed values come from the server-rendered controls, never a second list in JS.
  var allowed = {
    sort: sorts,
    kind: tabs.map(function (a) { return a.getAttribute('data-kind'); }).filter(Boolean)
  };
  ['protocol', 'access', 'status'].forEach(function (f) {
    allowed[f] = Array.prototype.map
      .call(form.elements[f].options, function (o) { return o.value; })
      .filter(Boolean);
  });

  // Category pages (D40) come from the server-rendered tab links, never a list in JS.
  var paths = {};
  tabs.forEach(function (a) {
    var k = a.getAttribute('data-kind');
    var path = new URL(a.getAttribute('href'), location.href).pathname;
    if (k && path !== '/') paths[k] = path;
  });
  var cats = Array.prototype.slice.call(document.querySelectorAll('.cat[data-kind]'));
  var picksTab = document.querySelector('.tab[data-picks]');
  var dir = document.querySelector('main.dir');

  var items = Array.prototype.map.call(list.children, function (el) {
    var r = rowFromData(el.dataset);
    r.el = el;
    return r;
  });
  // The order on screen: the sort, and whether picks lead (D47).
  var orderKey = function (p) { return p.sort + (p.picks ? '+picks' : ''); };
  var currentOrder = orderKey(paramsFor(location.pathname, location.search, allowed, paths));

  function formParams() {
    var p = {
      q: cleanQuery(search.value),
      multi: form.elements.multi.checked,
      dormant: form.elements.dormant.checked,
      sort: form.elements.sort.value,
      picks: form.elements.picks.value === '1'
    };
    FIELDS.forEach(function (f) { p[f] = form.elements[f].value; });
    return p;
  }

  function withOverride(p, key, value) {
    var o = {};
    Object.keys(p).forEach(function (k) { o[k] = p[k]; });
    o[key] = value;
    // A kind and the Picks tab are exclusive (D47).
    if (key === 'kind') o.picks = false;
    if (key === 'picks' && value) o.kind = '';
    return hrefFor(o, sorts[0], paths);
  }

  // The heading, title and search placeholder for the kind (D40), and the picks' notes
  // (D47). The server rendered all of them; this only shows and hides.
  function syncCategory(p) {
    var k = paths[p.kind] ? p.kind : '';
    cats.forEach(function (c) {
      var on = c.getAttribute('data-kind') === k;
      if (c.hidden === on) c.hidden = !on;
      if (on) {
        document.title = c.getAttribute('data-title');
        search.setAttribute('placeholder', c.getAttribute('data-search'));
      }
    });
    if (p.picks) dir.setAttribute('data-picks', '1'); else dir.removeAttribute('data-picks');
  }

  // Keep tabs, sort headers and the filter count in step with the state.
  function syncControls(p) {
    tabs.forEach(function (a) {
      var k = a.getAttribute('data-kind');
      if (!p.picks && k === p.kind) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current');
      a.setAttribute('href', withOverride(p, 'kind', k));
    });
    if (picksTab) {
      if (p.picks) picksTab.setAttribute('aria-current', 'true'); else picksTab.removeAttribute('aria-current');
      picksTab.setAttribute('href', withOverride(p, 'picks', true));
    }
    sortLinks.forEach(function (a) {
      var s = a.getAttribute('data-sort');
      var active = s === p.sort;
      // The active sort link is aria-current (headers and the phone copies in Filters alike).
      if (active) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current');
      a.querySelector('.ind').textContent = active ? '↓' : '';
      a.setAttribute('href', withOverride(p, 'sort', s));
    });
    var n = (p.protocol ? 1 : 0) + (p.access ? 1 : 0) + (p.status ? 1 : 0) + (p.multi ? 1 : 0) + (p.dormant ? 1 : 0);
    fcount.textContent = n ? ' ' + n : '';
  }

  // `push`: a kind tab was followed, so it gets its own history entry (D40); everything
  // else (typing, filters, sorting) replaces the current one.
  function update(push) {
    var p = formParams();
    var result = apply(items, p, sorts);
    var shown = 0;
    if (orderKey(p) !== currentOrder) {
      var frag = document.createDocumentFragment();
      result.forEach(function (x) {
        frag.appendChild(x.row.el);
        if (x.row.exp) frag.appendChild(x.row.exp); // an expansion travels with its row
      });
      list.appendChild(frag);
      currentOrder = orderKey(p);
    }
    result.forEach(function (x) {
      if (x.visible) shown++;
      if (x.row.el.hidden === x.visible) x.row.el.hidden = !x.visible;
      if (x.row.exp) x.row.exp.hidden = !x.visible || !x.row.open;
    });
    empty.hidden = shown > 0;
    count.textContent = shown + ' apps shown';
    syncControls(p);
    syncCategory(p);
    var href = hrefFor(p, sorts[0], paths);
    if (push === true) {
      if (href !== location.pathname + location.search) history.pushState(null, '', href);
    } else {
      history.replaceState(null, '', href + location.hash);
    }
  }

  // Back and forward between kinds: restore the controls from the URL and filter again.
  function restore() {
    var p = paramsFor(location.pathname, location.search, allowed, paths);
    search.value = p.q;
    FIELDS.forEach(function (f) { form.elements[f].value = p[f]; });
    form.elements.multi.checked = p.multi;
    form.elements.dormant.checked = p.dormant;
    form.elements.sort.value = p.sort;
    form.elements.picks.value = p.picks ? '1' : '';
    update(false);
  }
  window.addEventListener('popstate', restore);

  form.addEventListener('submit', function (e) { e.preventDefault(); update(false); });
  form.addEventListener('input', function (e) { if (e.target === search) update(false); });
  form.addEventListener('change', function (e) { if (e.target !== search && e.target.id !== 'ft') update(false); });

  // Kind tabs and sort headers are links; apply them in place instead of navigating.
  tabs.forEach(function (a) {
    a.addEventListener('click', function (e) {
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
      e.preventDefault();
      form.elements.kind.value = a.getAttribute('data-kind');
      form.elements.picks.value = '';
      update(true);
    });
  });
  if (picksTab) {
    picksTab.addEventListener('click', function (e) {
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
      e.preventDefault();
      form.elements.kind.value = '';
      form.elements.picks.value = '1';
      update(true);
    });
  }
  sortLinks.forEach(function (a) {
    a.addEventListener('click', function (e) {
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
      e.preventDefault();
      form.elements.sort.value = a.getAttribute('data-sort');
      update(false);
    });
  });

  var hint = document.querySelector('.keyhint');
  if (hint) hint.hidden = false;
  // The "/" key hint in the search box: shortcuts need JS and a keyboard.
  var slash = document.querySelector('.slash');
  if (slash && window.matchMedia && matchMedia('(hover: hover) and (pointer: fine)').matches) slash.hidden = false;

  // ---- Status refresh (SPEC §12.8) -----------------------------------------------------
  // Every 60 s (and when the tab becomes visible) update status, players and uptime in
  // place. Never reorder rows or change which rows are shown: no layout movement. The new
  // status is kept on the row so the next filter action uses it.

  var REFRESH_MS = 60000;

  function setCell(cell, text, srText) {
    if (!cell) return;
    var want = text ? text + srText : '';
    if (cell.textContent === want) return;
    cell.textContent = '';
    if (text) {
      cell.appendChild(document.createTextNode(text));
      var sr = document.createElement('span');
      sr.className = 'sr';
      sr.textContent = srText;
      cell.appendChild(sr);
    }
  }

  function applyStatus(d) {
    if (!d || !d.apps) return;
    items.forEach(function (r) {
      var s = d.apps[r.slug];
      if (!s) return;
      var dot = r.el.querySelector('.st');
      if (r.status !== s.status) {
        r.status = s.status;
        r.el.setAttribute('data-status', s.status);
        dot.className = 'st st-' + s.status;
        dot.setAttribute('aria-label', s.label);
      }
      dot.setAttribute('title', s.title);
      setCell(r.el.querySelector('.pl'), s.players_text, ' online');
      setCell(r.el.querySelector('.ut'), s.uptime_text, ' uptime, 30 days');
    });
    // Update only the numbers present; the line's form (online total vs. live/up counts,
    // D27) changes on the next page load, never in place.
    var on = document.getElementById('online-n');
    if (on && d.headline === 'online') on.textContent = d.online_total_text;
    var live = document.getElementById('live-n');
    if (live) live.textContent = d.live_count_text;
    var up = document.getElementById('up-n');
    if (up) up.textContent = d.up_count_text;
  }

  function refresh() {
    if (document.hidden || !window.fetch) return;
    fetch('/api/status.json', { cache: 'no-store' })
      .then(function (res) { return res.ok ? res.json() : null; })
      .then(applyStatus)
      .catch(function () { /* offline or server busy: try again next time */ });
  }

  setInterval(refresh, REFRESH_MS);
  document.addEventListener('visibilitychange', function () { if (!document.hidden) refresh(); });

  // ---- Inline expand (SPEC §12.6) ------------------------------------------------------
  // The expansion is its own row (li.exp, role=row, one cell) right after the app's row,
  // so the list stays a valid ARIA table. Fetched on first open, cached, refreshed when
  // re-opened after more than 60 s. Several rows can be open at once.

  var FRAGMENT_TTL_MS = 60000;
  var bySlug = {};
  items.forEach(function (r) { bySlug[r.slug] = r; });

  function loadFragment(r) {
    var cell = r.exp.firstChild;
    var stale = !r.fetchedAt || Date.now() - r.fetchedAt > FRAGMENT_TTL_MS;
    if (!stale) return;
    if (!r.fetchedAt) cell.innerHTML = '<div class="xp"><p class="loading">Loading…</p></div>';
    fetch('/a/' + encodeURIComponent(r.slug) + '/fragment', { cache: 'no-store' })
      .then(function (res) { if (!res.ok) throw new Error(res.status); return res.text(); })
      .then(function (html) {
        // Server-rendered, escaped HTML from our own origin (no scripts; CSP applies).
        cell.innerHTML = html;
        setupCharts(cell);
        r.fetchedAt = Date.now();
      })
      .catch(function () {
        if (!r.fetchedAt) cell.innerHTML = '<div class="xp"><p class="loading">Couldn’t load details. <a href="/a/' + encodeURIComponent(r.slug) + '">Open the app page</a>.</p></div>';
      });
  }

  function setOpen(r, open) {
    if (open && !r.exp) {
      var li = document.createElement('li');
      li.className = 'exp';
      li.setAttribute('role', 'row');
      li.id = 'exp-' + r.slug;
      var cell = document.createElement('div');
      cell.setAttribute('role', 'cell');
      li.appendChild(cell);
      r.exp = li;
      r.el.parentNode.insertBefore(li, r.el.nextSibling);
      r.el.setAttribute('aria-controls', li.id);
    }
    r.open = open;
    r.el.setAttribute('aria-expanded', open ? 'true' : 'false');
    if (r.exp) r.exp.hidden = !open || r.el.hidden;
    if (open) loadFragment(r);
  }

  function toggle(r) { setOpen(r, !r.open); }

  function rowItem(el) { return el ? bySlug[el.id] : null; }

  // Clicking a row (outside its links' modifier-clicks and the copy target) expands it.
  // Without JS the name is a plain link to /a/<slug>.
  list.addEventListener('click', function (e) {
    if (e.defaultPrevented || e.button !== 0) return;
    var t = e.target;
    if (!t.closest || t.closest('.cmd, .exp')) return;
    var a = t.closest('a');
    if (a && (e.metaKey || e.ctrlKey || e.shiftKey || !a.closest('.nm'))) return;
    var r = rowItem(t.closest('.row'));
    if (!r) return;
    e.preventDefault();
    toggle(r);
  });

  function openSlug(slug, focus) {
    var r = bySlug[slug];
    if (!r || r.el.hidden) return false;
    setOpen(r, true);
    r.el.scrollIntoView({ block: 'start' });
    if (focus) r.el.focus({ preventScroll: true });
    return true;
  }

  // Deep links: /#slug opens that row (on load and on hash changes).
  function openFromHash() {
    var slug = decodeURIComponent(location.hash.replace(/^#/, ''));
    if (slug) openSlug(slug, true);
  }
  window.addEventListener('hashchange', openFromHash);
  openFromHash();

  // ---- Text previews on hover (D46) ----------------------------------------------------
  // Desktop only (a mouse that hovers). Rows with a preview carry data-tp (only the flag;
  // previews are never in the list HTML). No delays: entering such a row opens the panel
  // at once and starts loading its preview from /a/<slug>/preview (once per page). Until
  // it arrives the panel is an empty 80x25 screen; the preview fills it in place (the same
  // size, so nothing moves). Entering another row switches the panel at once; a row
  // without a preview, leaving the list, Esc or scrolling closes it at once. Rows without
  // a preview fetch nothing. The panel is fixed beside the row.

  if (window.matchMedia && matchMedia('(hover: hover) and (pointer: fine)').matches) {
    // A terminal window (D47): a mono title bar with the row's connect command, then the
    // screen. The bar's text is copied from the row, so it follows private connect.
    var pop = document.createElement('div');
    pop.className = 'tp-pop';
    pop.hidden = true;
    pop.setAttribute('aria-hidden', 'true');
    var popBar = document.createElement('div');
    popBar.className = 'tp-bar';
    var popBody = document.createElement('div');
    popBody.className = 'tp-body';
    pop.appendChild(popBar);
    pop.appendChild(popBody);
    document.body.appendChild(pop);
    var previews = {};    // slug -> fragment HTML, '' = none
    var loading = {};     // slug -> true while its fetch runs
    var failed = {};      // slug -> true if its last fetch failed (retried on the next hover)
    var curRow = null;    // the row under the mouse
    var hoverRow = null;  // the row whose preview is wanted (null after Esc or scroll)
    var closePop = function () {
      hoverRow = null;
      pop.hidden = true;
    };
    var head = document.querySelector('.dir .head');
    var placePop = function (row) {
      var r = row.getBoundingClientRect();
      var listBox = list.getBoundingClientRect();
      var vw = document.documentElement.clientWidth;
      // D47: sized to the preview's used cells (data-tp="62x14"), at least 40 columns.
      var dims = (row.getAttribute('data-tp') || '').split('x');
      var cols = Math.min(80, Math.max(40, +dims[0] || 80));
      var rows = Math.min(25, Math.max(1, +dims[1] || 25));
      pop.style.setProperty('--tp-cols', cols);
      pop.style.setProperty('--tp-rows', rows);
      // At 11 px, or smaller when the window can't fit the columns (0.6025 em per column).
      var size = Math.max(6, Math.min(11, (Math.min(vw - 32, listBox.width) - 26) / (cols * 0.6025)));
      pop.style.setProperty('--tp-size', size + 'px');
      pop.style.left = '0px';
      pop.style.top = '0px';
      pop.style.visibility = 'hidden';
      pop.hidden = false;
      var w = pop.offsetWidth, h = pop.offsetHeight;
      // Docked at the list's right edge; below the row, else above it, never under the
      // sticky bars (desktop).
      var minTop = Math.max(8, head && getComputedStyle(head).position === 'sticky' ? head.getBoundingClientRect().bottom + 6 : 8);
      var left = Math.max(16, Math.min(listBox.right - w, vw - 16 - w));
      var top = r.bottom + 6;
      if (top + h > window.innerHeight - 8) top = r.top - 6 - h;
      if (top < minTop) top = Math.max(minTop, window.innerHeight - 8 - h);
      pop.style.left = left + 'px';
      pop.style.top = top + 'px';
      pop.style.visibility = '';
    };
    // The empty screen shown until the preview arrives: the fragment's own structure, so
    // it has exactly the same size.
    var emptyScreen = function () {
      var fig = document.createElement('figure');
      fig.className = 'tpv';
      var box = document.createElement('div');
      box.className = 'tp-box';
      var pre = document.createElement('pre');
      pre.className = 'tp';
      box.appendChild(pre);
      fig.appendChild(box);
      return fig;
    };
    // Show hoverRow's panel: its preview if loaded, else the empty screen, filled in when
    // the preview arrives.
    var tryShow = function () {
      if (!hoverRow) return;
      var slug = hoverRow.id, html = previews[slug];
      if (html === '' || failed[slug]) {
        // No preview (or it couldn't load): nothing to show.
        pop.hidden = true;
        return;
      }
      var filled = pop.getAttribute('data-filled') === '1';
      if (pop.getAttribute('data-slug') !== slug || (html !== undefined && !filled)) {
        if (html === undefined) {
          popBody.textContent = '';
          popBody.appendChild(emptyScreen());
          pop.setAttribute('data-filled', '0');
        } else {
          // Server-rendered, escaped HTML from our own origin (no scripts; CSP applies).
          popBody.innerHTML = html;
          pop.setAttribute('data-filled', '1');
        }
        var code = hoverRow.querySelector('.cmd code');
        popBar.textContent = code ? code.textContent : '';
        pop.setAttribute('data-slug', slug);
      }
      placePop(hoverRow);
    };
    var load = function (slug) {
      if (slug in previews || loading[slug]) return;
      loading[slug] = true;
      delete failed[slug];
      fetch('/a/' + encodeURIComponent(slug) + '/preview')
        .then(function (res) {
          // 200 = a preview, 204 = none (both kept); anything else (429, 5xx) isn't kept,
          // so a later hover tries again.
          if (res.status === 200) return res.text();
          if (res.status === 204) return '';
          throw new Error(res.status);
        })
        .then(function (html) { previews[slug] = html; })
        .catch(function () { failed[slug] = true; })
        .then(function () {
          delete loading[slug];
          if (hoverRow && hoverRow.id === slug) tryShow();
        });
    };
    // mouseover finds a new row; mousemove also catches the first movement after a scroll
    // (which forgets the row under the mouse). After Esc the row stays remembered, so the
    // panel stays shut until the mouse reaches another row.
    var onPointer = function (e) {
      var row = (e.target.closest && e.target.closest('li.row')) || null;
      if (row === curRow) return;
      curRow = row;
      hoverRow = row;
      if (!row) { pop.hidden = true; return; }
      if (row.hasAttribute('data-tp')) load(row.id);
      else previews[row.id] = '';
      tryShow();
    };
    list.addEventListener('mouseover', onPointer);
    list.addEventListener('mousemove', onPointer);
    list.addEventListener('mouseleave', function () {
      curRow = null;
      closePop();
    });
    window.addEventListener('scroll', function () { closePop(); curRow = null; }, { passive: true });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape') closePop(); });
  }

  // ---- Private connect: the toggle (SPEC §11) -----------------------------------------
  // Only the directory has the toggle; applying the setting happens on every page (above).

  var pc = document.getElementById('pc');
  var pcOn = document.getElementById('pc-on');
  if (pc && pcOn) {
    pcOn.checked = readPc();
    pc.hidden = false;
    pcOn.addEventListener('change', function () { writePc(pcOn.checked); applyPc(pcOn.checked); });
  }

  // ---- Keyboard ----------------------------------------------------------------------

  function visibleRows() {
    return Array.prototype.filter.call(list.children, function (el) { return !el.hidden && el.classList.contains('row'); });
  }

  function focusedRow() {
    var a = document.activeElement;
    if (!a || !a.closest) return null;
    var exp = a.closest('.exp');
    return exp ? exp.previousElementSibling : a.closest('.row');
  }

  function moveFocus(delta) {
    var rows = visibleRows();
    if (!rows.length) return;
    var i = rows.indexOf(focusedRow());
    var next = i < 0 ? (delta > 0 ? 0 : rows.length - 1) : Math.min(rows.length - 1, Math.max(0, i + delta));
    rows[next].focus();
    rows[next].scrollIntoView({ block: 'nearest' });
  }

  function isTyping(t) {
    return t && (t.isContentEditable || /^(INPUT|SELECT|TEXTAREA)$/.test(t.tagName));
  }

  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    var t = e.target;
    if (e.key === 'Escape') {
      if (!keys.hidden) { keys.hidden = true; return; }
      if (t === search) {
        if (search.value) { search.value = ''; update(false); } else { search.blur(); }
        return;
      }
      if (isTyping(t)) { t.blur(); return; }
      var r = focusedRow();
      var it = rowItem(r);
      if (it && it.open) { setOpen(it, false); r.focus(); return; } // Esc collapses first
      if (r) r.blur();
      return;
    }
    if (isTyping(t)) return;
    // Enter on the row itself (not on a link or the copy target) or `o`: toggle expand.
    if ((e.key === 'Enter' && t.classList && t.classList.contains('row')) || e.key === 'o') {
      var fr = rowItem(focusedRow());
      if (fr) { e.preventDefault(); toggle(fr); }
      return;
    }
    switch (e.key) {
      case '/':
        e.preventDefault();
        search.focus();
        search.select();
        break;
      case 'j':
        e.preventDefault();
        moveFocus(1);
        break;
      case 'k':
        e.preventDefault();
        moveFocus(-1);
        break;
      case 'c': {
        var row = focusedRow();
        var cmd = row && row.querySelector('.cmd[role="button"]');
        if (cmd) { e.preventDefault(); copyFrom(cmd); }
        break;
      }
      case '?':
        e.preventDefault();
        keys.hidden = !keys.hidden;
        break;
    }
  });
})();
