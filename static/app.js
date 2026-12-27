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
      // D57: the row's languages, lowercase ("english chinese").
      lang: String(d.lang || '').split(' ').filter(Boolean),
      o: String(d.o || '').split(' ').map(Number)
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
    p.sort = allowed.sort.indexOf(s) >= 0 ? s : allowed.sort[0];
    // D57: lowercase, like the server; only languages the Language filter offers.
    var l = last('language').toLowerCase();
    p.language = (allowed.language || []).indexOf(l) >= 0 ? l : '';
    return p;
  }

  function matches(r, p, tokens) {
    if (r.dormant && !p.dormant) return false;
    if (p.multi && !r.multi) return false;
    if (p.language && (r.lang || []).indexOf(p.language) < 0) return false;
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
  function apply(rows, p, sorts) {
    var si = Math.max(0, sorts.indexOf(p.sort));
    var tokens = tokensOf(p.q);
    return rows
      .slice()
      .sort(function (a, b) { return a.o[si] - b.o[si]; })
      .map(function (r) { return { row: r, visible: matches(r, p, tokens) }; });
  }

  // Query string with defaults omitted (mirrors Query::to_query_string).
  function serialize(p, defaultSort) {
    var sp = new URLSearchParams();
    if (p.q) sp.append('q', p.q);
    FIELDS.forEach(function (f) { if (p[f]) sp.append(f, p[f]); });
    if (p.language) sp.append('language', p.language);
    if (p.multi) sp.append('multi', '1');
    if (p.dormant) sp.append('dormant', '1');
    if (p.sort !== defaultSort) sp.append('sort', p.sort);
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
    if (k) p.kind = k;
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
    copyText(text).then(function () {
      show('Copied');
      countCopy(el);
    }, function () { show('Failed'); });
  }

  // 0.3.7 (D61): one more copy of this listing's connect command, counted per listing per
  // day (nothing about who copied). Only listing commands (in a row, or the app page's
  // connect line) carry a data-slug; fire-and-forget, never blocks or reports errors.
  function countCopy(el) {
    var holder = el.closest && el.closest('li.row[data-slug], .connect[data-slug]');
    var slug = holder && holder.getAttribute('data-slug');
    if (!slug || !window.fetch) return;
    try {
      fetch('/api/copy/' + encodeURIComponent(slug), { method: 'POST', keepalive: true, credentials: 'same-origin' })
        .catch(function () {});
    } catch (err) { /* counting is best-effort */ }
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

  // ---- Every page: the history chart (0.3.0) -------------------------------------------
  // The range links work without JS (?range= on the app page). With JS they swap the chart
  // in place from /a/<slug>/chart (cached per range), in the expanded row and on the app
  // page alike. Hover shows the bucket under the pointer in the chart's label. Delegated,
  // so charts that arrive later (expanded rows, swapped ranges) need no setup.

  var chartCache = {};
  document.addEventListener('click', function (e) {
    var a = e.target.closest && e.target.closest('figure[data-range-chart] .ranges a[data-range]');
    if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
    e.preventDefault();
    var fig = a.closest('figure[data-range-chart]');
    var url = '/a/' + encodeURIComponent(fig.getAttribute('data-range-chart')) + '/chart?range=' + encodeURIComponent(a.getAttribute('data-range'));
    var swap = function (html) {
      if (!fig.isConnected) return;
      var box = document.createElement('div');
      // Server-rendered, escaped HTML from our own origin (no scripts; CSP applies).
      box.innerHTML = html;
      var next = box.firstElementChild;
      if (!next) return;
      fig.replaceWith(next);
      var cur = next.querySelector('.ranges a[aria-current="true"]');
      if (cur) cur.focus();
      // On the app page the URL follows, so the range can be shared or reloaded.
      if (location.pathname === a.pathname) history.replaceState(null, '', a.getAttribute('href'));
    };
    if (chartCache[url]) { swap(chartCache[url]); return; }
    fetch(url)
      .then(function (res) { if (!res.ok) throw new Error(res.status); return res.text(); })
      .then(function (html) { chartCache[url] = html; swap(html); })
      .catch(function () { location.href = a.href; });
  });
  function chartRead(fig, text) {
    var read = fig.querySelector('.range-read');
    if (read) read.textContent = text == null ? read.getAttribute('data-default') : text;
  }
  document.addEventListener('pointermove', function (e) {
    var svg = e.target.closest && e.target.closest('figure[data-range-chart] svg.range-plot');
    if (!svg) return;
    var fig = svg.closest('figure[data-range-chart]');
    var tips = (fig.getAttribute('data-tips') || '').split('\n');
    var r = svg.getBoundingClientRect();
    if (!r.width || !tips.length) return;
    var i = Math.min(tips.length - 1, Math.max(0, Math.floor((e.clientX - r.left) / r.width * tips.length)));
    chartRead(fig, tips[i]);
  });
  document.addEventListener('pointerout', function (e) {
    var svg = e.target.closest && e.target.closest('figure[data-range-chart] svg.range-plot');
    if (svg && !(e.relatedTarget && svg.contains(e.relatedTarget))) chartRead(svg.closest('figure[data-range-chart]'), null);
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
  // The Language filter (D57) is there only when some listing reports a language.
  var langSel = form.elements.language;
  allowed.language = langSel
    ? Array.prototype.map.call(langSel.options, function (o) { return o.value; }).filter(Boolean)
    : [];

  // Category pages (D40) come from the server-rendered tab links, never a list in JS.
  var paths = {};
  tabs.forEach(function (a) {
    var k = a.getAttribute('data-kind');
    var path = new URL(a.getAttribute('href'), location.href).pathname;
    if (k && path !== '/') paths[k] = path;
  });
  var cats = Array.prototype.slice.call(document.querySelectorAll('.cat[data-kind]'));
  var startSection = document.querySelector('section.start');
  var picks = Array.prototype.slice.call(document.querySelectorAll('.picks li[data-kind]'));
  var newline = document.querySelector('.newline');

  var items = Array.prototype.map.call(list.children, function (el) {
    var r = rowFromData(el.dataset);
    r.el = el;
    return r;
  });
  var currentSort = parseParams(location.search, allowed).sort;

  function formParams() {
    var p = {
      q: cleanQuery(search.value),
      multi: form.elements.multi.checked,
      dormant: form.elements.dormant.checked,
      sort: form.elements.sort.value
    };
    FIELDS.forEach(function (f) { p[f] = form.elements[f].value; });
    p.language = langSel ? langSel.value : '';
    return p;
  }

  function withOverride(p, key, value) {
    var o = {};
    Object.keys(p).forEach(function (k) { o[k] = p[k]; });
    o[key] = value;
    return hrefFor(o, sorts[0], paths);
  }

  // The heading, title, search placeholder, Start here and New this week for the kind
  // (D40). The server rendered all of them; this only shows and hides.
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
    var shown = 0;
    picks.forEach(function (li) {
      var visible = !k || li.getAttribute('data-kind') === k;
      li.hidden = !visible;
      // Phones show only the first 4 picks shown.
      if (visible && shown >= 4) li.setAttribute('data-extra', '1'); else li.removeAttribute('data-extra');
      if (visible) shown++;
    });
    if (startSection) startSection.hidden = shown === 0;
    if (newline) newline.hidden = !!k;
  }

  // Keep tabs, sort headers and the filter count in step with the state.
  function syncControls(p) {
    tabs.forEach(function (a) {
      var k = a.getAttribute('data-kind');
      if (k === p.kind) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current');
      a.setAttribute('href', withOverride(p, 'kind', k));
    });
    sortLinks.forEach(function (a) {
      var s = a.getAttribute('data-sort');
      var active = s === p.sort;
      // The active sort link is aria-current (headers and the phone copies in Filters alike).
      if (active) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current');
      a.querySelector('.ind').textContent = active ? '↓' : '';
      a.setAttribute('href', withOverride(p, 'sort', s));
    });
    var n = (p.protocol ? 1 : 0) + (p.access ? 1 : 0) + (p.status ? 1 : 0) + (p.language ? 1 : 0) +
      (p.multi ? 1 : 0) + (p.dormant ? 1 : 0);
    fcount.textContent = n ? ' · ' + n : '';
  }

  // `push`: a kind tab was followed, so it gets its own history entry (D40); everything
  // else (typing, filters, sorting) replaces the current one.
  function update(push) {
    var p = formParams();
    var result = apply(items, p, sorts);
    var shown = 0;
    if (p.sort !== currentSort) {
      var frag = document.createDocumentFragment();
      result.forEach(function (x) {
        frag.appendChild(x.row.el);
        if (x.row.exp) frag.appendChild(x.row.exp); // an expansion travels with its row
      });
      list.appendChild(frag);
      currentSort = p.sort;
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
    if (langSel) langSel.value = p.language;
    form.elements.multi.checked = p.multi;
    form.elements.dormant.checked = p.dormant;
    form.elements.sort.value = p.sort;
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
      update(true);
    });
  });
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

  // ---- Status refresh (SPEC §12.8) -----------------------------------------------------
  // Every 60 s (and when the tab becomes visible) update status, players and uptime in
  // place. Never reorder rows or change which rows are shown: no layout movement. The new
  // status is kept on the row so the next filter action uses it.

  var REFRESH_MS = 60000;
  // Same texts as `STATIC_HINT`, `NO_PLAYERS_HINT` and `UPTIME_NEW_HINT` in
  // src/domain/listing.rs.
  var STATIC_HINT = "This count hasn't changed in 48 hours and may not be live";
  var NO_PLAYERS_HINT = "This server doesn't report a player count (MSSP)";
  var UPTIME_NEW_HINT = 'Checked for less than a day';

  // Rebuilds a cell as the server renders it: `base` plus `extra` classes, an optional
  // title, the visible text (aria-hidden when `hide`) and screen-reader text.
  function fillCell(cell, base, extra, title, text, srText, hide) {
    if (!cell) return;
    cell.className = extra ? base + ' ' + extra : base;
    if (title) cell.setAttribute('title', title);
    else cell.removeAttribute('title');
    if (cell.textContent === text + srText) return;
    cell.textContent = '';
    var t;
    if (hide) {
      t = document.createElement('span');
      t.setAttribute('aria-hidden', 'true');
      t.textContent = text;
    } else {
      t = document.createTextNode(text);
    }
    cell.appendChild(t);
    var sr = document.createElement('span');
    sr.className = 'sr';
    sr.textContent = srText;
    cell.appendChild(sr);
  }

  // directory.rs `players_cell`: a count, a static count (D52), or no count (D55).
  function setPlayers(cell, s) {
    if (!s.players_text) fillCell(cell, 'pl', 'pn', NO_PLAYERS_HINT, '–', 'No player count. ' + NO_PLAYERS_HINT, true);
    else if (s.players_static) fillCell(cell, 'pl', 'ps', STATIC_HINT, s.players_text, ' online. ' + STATIC_HINT);
    else fillCell(cell, 'pl', '', '', s.players_text, ' online');
  }

  // directory.rs `uptime_cell` (D54): the figure and its period, or "new".
  function setUptime(cell, s) {
    if (!s.uptime_text) {
      fillCell(cell, 'ut', 'un', UPTIME_NEW_HINT, 'new', ' uptime. ' + UPTIME_NEW_HINT);
      return;
    }
    var days = s.uptime_days || 30;
    var period = days === 1 ? '1 day' : days + ' days';
    fillCell(cell, 'ut', '', days < 30 ? 'Over the last ' + period : '', s.uptime_text, ' uptime, ' + period);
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
      setPlayers(r.el.querySelector('.pl'), s);
      setUptime(r.el.querySelector('.ut'), s);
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

  // Start here / New this week: open the row in place when it's in the list.
  Array.prototype.forEach.call(document.querySelectorAll('a.jump[data-slug]'), function (a) {
    a.addEventListener('click', function (e) {
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
      if (openSlug(a.getAttribute('data-slug'), true)) e.preventDefault();
    });
  });

  // ---- Greeting previews on hover (D46, 0.3.0) ----------------------------------------
  // Desktop only (a pointer that hovers). Right after the page loads, one request fetches
  // every preview at once (/previews.json, cached); after that the popup shows the moment
  // the pointer enters a row, or a row gets keyboard focus, with no delay, no fade and no
  // network request. It leaves with the pointer, on blur, Esc or scroll. Fixed beside the
  // row, so nothing moves. Previews are never in the list HTML.

  if (window.matchMedia && matchMedia('(hover: hover) and (pointer: fine)').matches && window.fetch) {
    var previews = null;
    var pop = document.createElement('div');
    pop.className = 'tp-pop';
    pop.hidden = true;
    pop.setAttribute('aria-hidden', 'true');
    document.body.appendChild(pop);
    var popRow = null;
    var hidePop = function () { popRow = null; pop.hidden = true; };
    var showPop = function (row) {
      if (row === popRow) return;
      var html = previews && row && previews[row.id];
      if (!html) { hidePop(); return; }
      popRow = row;
      // Server-rendered, escaped HTML from our own origin (no scripts; CSP applies).
      pop.innerHTML = html;
      var r = row.getBoundingClientRect();
      var listBox = list.getBoundingClientRect();
      var vw = document.documentElement.clientWidth;
      // 80 columns plus a cell of padding each side (82 × 0.6 em) at 11 px, or smaller when
      // the window can't fit them.
      var size = Math.max(6, Math.min(11, Math.min(vw - 32, listBox.width) / 49.2));
      pop.style.setProperty('--tp-size', size + 'px');
      pop.style.left = '0px';
      pop.style.top = '0px';
      pop.style.visibility = 'hidden';
      pop.hidden = false;
      var w = pop.offsetWidth, h = pop.offsetHeight;
      var left = Math.max(16, Math.min(listBox.right - w, vw - 16 - w));
      var top = r.bottom + 6;
      if (top + h > window.innerHeight - 8) top = r.top - 6 - h;
      if (top < 8) top = Math.max(8, window.innerHeight - 8 - h);
      pop.style.left = left + 'px';
      pop.style.top = top + 'px';
      pop.style.visibility = '';
    };
    fetch('/previews.json')
      .then(function (res) { return res.ok ? res.json() : {}; })
      .then(function (map) { previews = map || {}; })
      .catch(function () { previews = {}; });
    list.addEventListener('mouseover', function (e) {
      var row = e.target.closest && e.target.closest('li.row');
      if (row) showPop(row); else hidePop();
    });
    list.addEventListener('mouseleave', hidePop);
    list.addEventListener('focusin', function (e) {
      var row = e.target.closest && e.target.closest('li.row');
      if (row) showPop(row);
    });
    list.addEventListener('focusout', function (e) {
      if (!(e.relatedTarget && popRow && popRow.contains(e.relatedTarget))) hidePop();
    });
    // Focusing a row off screen scrolls it into view: keep its popup and move it along.
    window.addEventListener('scroll', function () {
      var row = popRow;
      if (row && row.contains(document.activeElement)) { popRow = null; showPop(row); } else hidePop();
    }, { passive: true });
    document.addEventListener('keydown', function (e) { if (e.key === 'Escape') hidePop(); });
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
