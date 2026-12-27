# PROGRESS.md — tty.directory

Tracks where the build is against `SPEC.md` §21. Updated at the end of each milestone.

## Status

| Milestone | Status |
|---|---|
| M1 — Skeleton & data | **Done, confirmed 2026-11-22.** |
| M2 — Directory page & design system | **Done, closed 2026-11-22.** Typeface chosen afterwards: IBM Plex Sans + Plex Mono (D26). |
| M3 — Network guard (connect half) & liveness | **Done, closed 2026-11-22.** |
| M4 — Telnet protocol & MSSP | **Done, closed 2026-11-22** (7 seed MUDs report player counts). |
| M5 — Expanded rows, app pages, discovery | **Done, closed 2026-11-23.** |
| M6 — Terminal interfaces | **Done, closed 2026-12-06** (hand check passed). |
| M6.5 — Single-user apps in scope (D32) | **Done, closed 2026-12-06** (hand check passed, together with M6's). |
| M7 — Accounts, likes, submissions | **Done, closed 2026-12-06** (hand check with your GitHub app passed; `.env` and `cargo dev-install` approved). |
| M8 — Claims & admin | **Done, closed 2026-12-06** (hand check: admin actions confirmed; the claim-results layout fixed during it). |
| M9 — Privacy, hardening, deploy | **Code complete; deploy acceptance pending** (2026-12-06). Not closed: see the launch checklist below. |
| M9.5 — Seed growth to ≥ 100 live listings | **Done, closed 2026-12-06**: 110 rows, all 110 live after a real import with probes. |
| Design tweak (mono font, `--fg-2` contrast, empty likes, Start here grid, 24 h uptime rule) | **Done** (2026-12-06): Geist Mono applied (D39). |
| M9.6 — Raw TCP apps (`nc`), kind `ssh-app` → `app` (D38) | **Done, closed 2026-12-06.** Start here on phones: names only (confirmed). Sticky desktop column headers added during review. |
| M9.8 — Status badges (D42) | **Done, closed 2026-12-08** ("Badges look great"; label background lightened to `#3a3b40` at your request; colors approved). |
| 0.3.0 — History kept forever, history chart, greetings, probe history (D44–D48) | **Deployed 2026-12-24** (0.1.0 → 0.3.0, migrations 9–11). See "0.3.0" below. |
| 0.3.9 — One-row mobile header, "Account" link at ≤ 600 px | See "0.3.9" below. |
| 0.3.8 — `/previews.json` cached (pre-launch load fix) | **Deployed 2026-12-27.** See "0.3.8" below. |
| 0.3.7 — Usage counters (D61), GoatCounter server-side (D60) | **Deployed 2026-12-27**; stats.tty.directory live. See "0.3.7" below. |
| 0.3.6 — Listing details (D56), language filter (D57), English names and editorial descriptions (D58), greeting preview (D59) | See "0.3.6" below. |
| 0.3.5 — Static player counts (D52), capitalized kinds (D53), never-blank cells (D54, D55), write transactions | **Deployed 2026-12-27.** See "0.3.5" below. |
| 0.3.4 — Players-first default sort (D50), greetings in other charsets (D51) | **Deployed 2026-12-27** (migration 14). See "0.3.4" below. |
| 0.3.2–0.3.3 — Seed from mu*index and LociTerm (D49), page cache, import fix | **Deployed and imported 2026-12-26**: 958 new listings, 968 live after verification. |
| 0.3.1 — MSSP snapshot fix, backup failure alert | **Deployed 2026-12-26.** Migration 12; 633 snapshots merged into 38. Nightly job verified every layer; `TTYD_BACKUP_MAX_AGE_HOURS=30` set and the 503 tested. See "0.3.1" below. |
| M9.7 — Findability extension (D40) and newcomer guides (D41) | **Done, closed 2026-12-07** (hand check at 340 px passed). Also: the small-phone layout fix, launch safety (`ttyd init`, prod never creates a database, exit 78, empty-database warning), the write lint, and Docker `restart: on-failure:3`. |

### Launch checklist (open: M9 deploy acceptance, do before launch)

In order for the **systemd** install (your choice), following only the README.

- [ ] **1. DNS and reverse DNS** (README "Before you start"):
  - `tty.directory` A/AAAA, `www` CNAME, `probe.tty.directory` A/AAAA;
  - at the VPS provider, the PTR of the VPS addresses set to `probe.tty.directory`, and it resolves back.
  - Do this first: it can take hours to propagate.
- [ ] **2. Move the VPS's own sshd to port 2200** (README step 1), with your provider's web console open. Check the mode first (`systemctl is-active ssh.socket`): on Ubuntu 22.10+ (incl. 24.04) the port changes only with `systemctl daemon-reload && systemctl restart ssh.socket`. Don't continue until `ss -tlnp` shows 2200 and `ssh -p 2200` works from a second terminal. After dropping 22, `ss -tlnp` must show only 2200.
- [ ] **3. Secrets** (README step 2):
  - a production GitHub OAuth app (callback `https://tty.directory/auth/github/callback`);
  - `TTYD_SESSION_KEY` (`openssl rand -hex 64`), `TTYD_ADMIN_GITHUB_IDS`, `TTYD_ADMIN_CONTACT`, `TTYD_SELF_IPS`, and `TTYD_INDEXNOW_KEY` (`openssl rand -hex 16`);
  - all in `/etc/ttyd/env`, `chmod 600`.
- [ ] **4. Release and install** (README "Releasing", then step 3): push, tag `v0.1.0`, and wait for the Release workflow (the first run ever, so watch it); on the server `update.sh 0.1.0`, then the user, settings and Caddyfile; `ttyd --version` shows the tagged commit. Then `ttyd init`, then `ttyd import /usr/share/ttyd/seed/sample.csv`, then `systemctl enable --now ttyd`. `systemctl status ttyd` should be active.
- [ ] **5. The missing-database stop**, checked once:
  - Run `sudo systemctl edit ttyd`, add `[Service]` / `Environment=TTYD_DB_PATH=/var/lib/ttyd/nope.sqlite`, then `sudo systemctl restart ttyd`.
  - `systemctl status ttyd` must show **failed** (not restarting), with `database not found at /var/lib/ttyd/nope.sqlite; run `ttyd init` for a first deploy` and exit status 78.
  - Then `sudo systemctl revert ttyd && sudo systemctl start ttyd`. Nothing named `nope.sqlite` may exist afterwards.
- [ ] **6. It works:**
  - `https://tty.directory/healthz` answers `ok`;
  - `ssh tty.directory` and `telnet tty.directory` show the directory;
  - GitHub login works and your account reaches `/admin`;
  - the first start logged `WARNING: THE DATABASE HAS NO LIVE APPS`, and after about 5 minutes the imported apps are live (a restart then logs no warning).
- [ ] **7. Caddy** serves valid certificates for `tty.directory` and redirects `www`.
- [ ] **8. Start here picks**, once the imports are live (M9.5, yours; commands below).
- [ ] **9. The SSH host key** (`/var/lib/ttyd/ssh_host_ed25519`) is backed up once, encrypted, with the secrets. Note its fingerprint from the start log.
- [x] **10. Litestream** replicates to the encrypted bucket (Cloudflare R2, always encrypted). Checked 2026-12-26: daily snapshots since 2026-12-20, lag under 30 s.
- [x] **11. The nightly timer** (done 2026-12-26). It had never run: the unit called `/usr/bin/runuser` (it's `/usr/sbin` on Ubuntu; fixed in the repo, commands now without paths) and the `offsite` rclone remote didn't exist (created as an alias for the R2 bucket with `no_head=true`, README "Backups"). A run writes a checked snapshot and copies it to `<bucket>/ttyd-backups/nightly` with no errors; next run 03:15 UTC nightly.
- [x] **12. The restore drill** passes on the VPS (2026-12-26): from Litestream (27 s behind live, `integrity ok`, same row counts incl. the two user-submitted apps, served by a probes-off `ttyd serve`) and from the off-site nightly copy (`integrity ok`, same counts).
- [ ] **13. An external uptime monitor** watches `/healthz` (and TCP port 22 if it can).
- [ ] **14. Reboot the VPS once:** `ttyd`, Caddy and Litestream come back by themselves (`enable`d units), and `/healthz` is `ok` again.
- [ ] **15. Render time on the VPS:** the README command gives p95 ≤ 20 ms. Optionally Lighthouse against the live site.
- [ ] **16. Search engines** (README "Search engines"):
  - `/<key>.txt` answers;
  - the log says `indexnow on` and later `indexnow: ping accepted`;
  - Google Search Console and Bing Webmaster Tools are verified by DNS with the sitemap submitted.

Start here picks for item 8 (M9.5, yours), as the `ttyd` user against the production database:

```sh
t() { sudo -u ttyd env TTYD_ENV=prod TTYD_DB_PATH=/var/lib/ttyd/ttyd.sqlite ttyd "$@"; }
t feature aardwolf 1 --note "Huge, friendly, great first MUD"
t feature tilde-town 2 --note "A cozy, friendly tilde"
t feature ssh-chat 3 --note "Chat with strangers over SSH"
t feature sdf-public-access-unix-system 4 --note "Public Unix since 1987"
t feature nethack-nethack-alt-org 5 --note "Watch or play NetHack live"
t feature telehack 6 --note "Explore a 1980s internet"
t feature vertrauen 7 --note "Home of Synchronet BBS"
t feature blinkenlights-ascii-star-wars 8 --note "Star Wars, in ASCII"
```

(Slugs as a fresh import of the seed creates them, checked on a scratch import. The site shows them within 30 seconds (the listing cache). With Docker instead: `docker compose exec ttyd ttyd feature …`.) Never feature FurryMUCK or SpinDizzy MUCK (adult areas).

Toolchain: rustc / cargo 1.94.1, x86_64-pc-windows-msvc (dev machine), edition 2024.

## 0.3.9 — One-row mobile header, "Account" link (2026-12-27)

- Bug (your report): logged in at 375 px, the header wrapped. The wordmark sat alone on a line with a gap below, "@login" was truncated, and "Log out" was pushed off-screen.
- Now at ≤ 600 px, logged in, the nav is "Random Submit Account". Account goes to `/me`, which already shows the login, the listings and a Log out button. Above 600 px the full nav (`@login · Log out`) is unchanged.
- The header never wraps (`flex-wrap: nowrap` on the header and the nav; the wordmark doesn't shrink). Below 400 px the gaps get smaller; below 360 px the nav text is 13 px, so the longest case (logged in, admin, 39-character login) fits at 320 px.
- Assumption: "below ~600 px" includes 600 itself (your "above 600 px keep the full nav").
- Browser check: at 320, 375, 414, 600 and 1280 px logged out, and at 320, 375, 414, 600, 601, 768 and 1280 px logged in as an admin with a 39-character login, in light and dark, it checks:
  - the header is one row, inside the viewport, with no clipping, no horizontal scroll and a height of at most 64 px;
  - the nav text is right for the width;
  - at ≤ 600 px the `/me` Log out button is on screen.
- Flow test: the header has both the wide and the Account links, and `/me` has the logout form. fmt, clippy, tests (305 unit, 167 integration) and the browser check (982 ok) all passed.

## 0.3.8 — `/previews.json` built once a minute (2026-12-27)

- Found in the pre-launch check (Hacker News): `/previews.json` was rebuilt for every request. It took ~95 ms of CPU with ~900 greetings, 364 KB gzipped; 20 concurrent requests took 2 s on the VPS's single core. Every desktop visitor fetches it once per page load.
- Now `web::preview::bundle` builds it at most once per `BUNDLE_TTL` (60 s), under an async mutex so a burst waits for one build. It serves the stored JSON or its stored gzip (`Vary: Accept-Encoding`).
- An admin's greeting hide, a listing hide and an owner's capture opt-out clear it at once (`AppState::clear_previews`).
- Test: the same bytes within the minute even after a new capture; gzip decodes to the same JSON. fmt, clippy, tests (305 unit, 167 integration), browser check all passed.

## 0.3.7 — Usage counters, GoatCounter (server-side) (2026-12-27)

- **Usage counters** (D61; migration 0016):
  - `terminal_daily`: sessions to our ssh and telnet per UTC day, by protocol, and unique clients. Counted when a shell starts (ssh) or a session starts (telnet), so bare port scans don't count.
  - Unique clients: SHA-256(per-day random salt ‖ IP) in `usage_clients_today`, with the salt in `usage_salt`. The first session of a new day deletes the previous day's salt and hashes. IPv4-mapped IPv6 counts as IPv4.
  - `copies_daily`: connect-command copies per listing per day, from a same-origin `POST /api/copy/<slug>` beacon after a successful copy. It is rate-limited (120/h per IP), always 204, and only counts for listing commands (rows and the app page's connect line, not badges or `ssh tty.directory`).
  - `/admin/stats`: by month, the last 30 days, and the 50 most copied listings over 30 days. All kept forever.
- **GoatCounter, server-side** (D60; your choice over the count.js script, so D13 and the CLAUDE.md rule stand):
  - `web::pageviews`: middleware decides before the handler (GET, `Sec-Fetch-Mode: navigate` + `Sec-Fetch-Dest: document`, no prefetch, allowlisted path) and reports after a 200 HTML response.
  - A bounded queue (1024) feeds a background sender: batches of ≤ 100, 2 s timeout, ≤ 4 requests/s. Drops are counted in the 5-minute metrics log line (`pageviews_sent`, `pageviews_dropped`), never per event.
  - Sends the path (no query), another site's referrer (no query), the user agent and the IP.
  - `net_guard::post_loopback`: the one outbound path to it, loopback addresses only, so the net_guard lint still holds.
  - Config: `TTYD_GOATCOUNTER_ADDR` (loopback only), `TTYD_GOATCOUNTER_HOST`, `TTYD_GOATCOUNTER_TOKEN` (all or none; the token is redacted in Debug).
- **What GoatCounter keeps** (checked in v2.7.0's source and on the VPS with a throwaway instance):
  - Default `collect` (190) excludes individual page views, so `hits` stays empty, and the IP sent appears nowhere in its DB. Only per-hour/per-day aggregates (paths, referrers, browsers, systems, countries) are kept. Sessions are in memory for 8 hours.
  - Its `data_retention` (minimum 31 days) deletes the aggregates too (`Site.DeleteOlderThan`), so it stays off: you chose aggregates forever.
  - The nightly backup fails if `hits` ever has rows.
- **Privacy page:** a "What we count" section (GoatCounter: what it gets and keeps, no cookies, self-hosted, never leaves the server, in-memory session up to 8 hours; terminal sessions; copies), plus retention and legal basis.
- Tests:
  - `tests/usage.rs`: counters increment; unique clients and the daily salt rotation; copies only from our origin and for real listings; no IP in any table (hex search, text and raw bytes); only real navigations reported (no Sec-Fetch headers, fragments, the chart swap, the live refresh, HEAD, redirects, 404, admin/owner/login/API/feed); pages answer normally with GoatCounter down; config all-or-nothing and loopback-only.
  - Unit tests for the allowlist, the navigation rule, referrers and a full queue.
  - Browser check: a copy sends exactly one beacon.
- Deploy files: `deploy/systemd/goatcounter.service`, `deploy/goatcounter-backup.sh` (run by `ttyd-backup.service`: snapshot, empty-`hits` check, off-site, restore drill), the `stats.tty.directory` block in `deploy/Caddyfile`, and the env example.
- Verified: fmt, clippy, tests (305 unit, 167 integration), browser check all passed.
- Note: I appended to `deploy/ttyd.env.example` with a shell heredoc instead of the Edit tool (ASCII, LF; checked).

### GoatCounter: install and update (systemd)

Install (once), as root:
1. DNS: `stats.tty.directory` A `5.222.87.128` and AAAA `2a01:4f9:c018:674::1` (or a CNAME to `tty.directory`).
2. `useradd --system --home /var/lib/goatcounter --shell /usr/sbin/nologin goatcounter`.
3. Download the pinned release and check it:
   - `curl -LO https://github.com/arp242/goatcounter/releases/download/v2.7.0/goatcounter-v2.7.0-linux-amd64.gz`
   - `echo "98d221cb9c8ef2bf76d8daa9cca647839f8d8b0bb5bc7400ff9337c5da834511  goatcounter-v2.7.0-linux-amd64.gz" | sha256sum -c -`
   - `gunzip` it and `install -m 755` it as `/usr/local/bin/goatcounter`.
   - The digest is GitHub's per-asset SHA-256 (`api.github.com/repos/arp242/goatcounter/releases/tags/<tag>`, field `digest`).
4. `install -d -o goatcounter -g goatcounter -m 750 /var/lib/goatcounter`, then as goatcounter:
   - `goatcounter db create site -createdb -db sqlite+/var/lib/goatcounter/goatcounter.sqlite3 -vhost stats.tty.directory -user.email <login email> -user.password <generated>`. The password goes in your password manager, never the repo.
5. Settings (sqlite, before the first start): `public` = `public` (read-only public dashboard). Leave `collect` and `data_retention` at their defaults (no individual page views, no retention).
6. `goatcounter db create apitoken -db … -user 1 -perm count -name ttyd`. Put the token in `/etc/ttyd/env` as `TTYD_GOATCOUNTER_TOKEN`, with `TTYD_GOATCOUNTER_ADDR=127.0.0.1:8081` and `TTYD_GOATCOUNTER_HOST=stats.tty.directory`.
7. Install the units and config:
   - copy `/usr/share/ttyd/deploy/systemd/goatcounter.service` and run `systemctl enable --now goatcounter`;
   - add the `stats.tty.directory` block from `deploy/Caddyfile` to `/etc/caddy/Caddyfile` and `systemctl reload caddy`;
   - restart ttyd.
8. Check: `sqlite3 /var/lib/goatcounter/goatcounter.sqlite3 'select count(*) from hits'` is 0 after real traffic; `systemctl start ttyd-backup` passes.

Update GoatCounter:
1. Read the release notes (watch for changes to `collect` defaults, `hits`, retention, the count API).
2. Download the new `goatcounter-vX-linux-amd64.gz`, and check it against its GitHub `digest`.
3. Back up the database first: `runuser -u goatcounter -- sqlite3 /var/lib/goatcounter/goatcounter.sqlite3 ".backup /var/lib/goatcounter/backups/before-vX.sqlite3"`.
4. `install -m 755` the new binary over `/usr/local/bin/goatcounter`, then `systemctl restart goatcounter` (`-automigrate` runs its migrations).
5. Check `systemctl status goatcounter`, the dashboard, and `select count(*) from hits` = 0 after some traffic. Update the pinned version and digest here.

## 0.3.6 — Listing details, language filter, editorial descriptions, greeting preview (2026-12-27)

- **Details** (D56): `domain::facts` (pure) from the latest MSSP, the `telnet_options` our session saw, the latest shown greeting (text, colours, and `app_previews.charset`, what its bytes were read as) and the latest SSH host key.
  - Observed beats reported. Values only MSSP gives are marked "reported by the server" (`.rp`, title plus screen-reader text); unknown lines are omitted.
  - On the app page / expanded row and in the terminal app view ("Online   since 1995"; "Host key" with the fingerprint unbroken, "Key type" below).
- **Charset detection** (revises D51): `preview::detect_cjk`. It runs chardetng, takes only GBK, Big5 or EUC-KR, needs an error-free decode and ≥ 80 % CJK among the non-ASCII characters, and runs only when nothing is declared or recorded. `decode_observed` returns what was used; `Capture::Screen` carries it.
- **Ideographic space fix** (found checking Doom of Lost Kingdoms): U+3000 went through `sanitize::screen_char` as a one-column space, so every full-width space in a CJK greeting shifted the rest of its row left. The screen now writes it as two spaces.
- **Language filter** (D57): `app_meta.language` (normalized names, filled by `record_meta`, backfilled on start by `db::backfill_languages`), `Query.language`, the Filters dropdown and `data-lang` on rows. app.js filters the same way, and the parity test has five language queries.
- **English names and editorial descriptions** (D58):
  - Migration 0015: `name_en`, `description_source`, `description_refs`; plus `app_previews.charset`, `app_meta.language`, and a recapture of every greeting.
  - `ttyd editorial FILE.csv [--dry-run]` (`src/editorial.rs`): sanitized; sources must be http(s); a description needs one. It never overwrites `description_source = 'owner'` (checked again inside the write); changes are logged without a user.
  - The edit form marks a changed description as the owner's and drops its sources. Existing descriptions were migrated: imported and never edited → editorial, else owner.
  - The admin app page shows who wrote it and the sources. The English name appears after the name in the row (in place of the tagline), under the heading on the app page, in `/listings.json` (`name_en`, `languages`), in JSON-LD (`alternateName`) and in the terminal ("English").
- **Greeting preview** (D59):
  - The screen alone: 1ch padding, no card; the caption ("Captured …" / "Last seen …") is below it; the popup gets `web::preview::screen` only.
  - Line height: Geist Mono's cell. hhea/typo ascent 1005 + descent 295 per 1000 = 1.3, measured with fonttools and in the browser (131 px at 100 px), rounded down to whole pixels.
  - The old box glyphs came from Courier New (Geist subset had none). Courier lacks rounded and heavy lines and sits on another baseline, so no line height could make them join.
  - `static/fonts/GeistMonoBox.woff2` (4.0 KB): U+2500–259F from the same Geist Mono 1.9.2 release, same weights, loaded only for those characters. Built with:
    - `python -m fontTools.varLib.instancer "GeistMono[wght].ttf" wght=400:500 -o inst.ttf`
    - `python -m fontTools.subset inst.ttf --unicodes=U+2500-259F --layout-features='*' --flavor=woff2 --output-file=static/fonts/GeistMonoBox.woff2` (fonttools 4.69.1)
  - Wide CJK cells: `preview::wide_cell` keeps a corner's stroke centred and runs its arms to the cell edges (`.wl`/`.wr`); full-width blocks are doubled.
  - Checked on the fixture's new box-drawn CJK logo (light, rounded, double, heavy, blocks) and the QSL board at 3× zoom.
- Crates: **chardetng** (Mozilla's encoding detector, used by Firefox; built on encoding_rs, already a dependency): guessing GBK/Big5/EUC-KR for undeclared greetings.
- Tests:
  - `domain::facts` unit tests: observed beats reported, missing omitted, CREATED plausibility, languages, host keys.
  - The detector: GBK, Big5, CP437 art and Latin-1 not taken.
  - `wide_cell` and U+3000.
  - `tests/details.rs`: facts end to end; the language filter and English names; editorial import never replacing an owner's text, dry run, idempotence, sources private.
  - The GBK greeting end to end in `tests/greetings.rs`.
  - Changed tests, with reasons:
    - the old "no charset → CP437" assertion, since D51 was revised at your request;
    - the old caption texts and popup surface, now D59;
    - the "one key: no Host key line" test, since the fingerprint is now always shown;
    - snapshots for the new lines.
  - The browser check covers:
    - no card and 1ch padding;
    - the caption below the screen;
    - line height in whole pixels, ≤ 1.3 em;
    - Geist's box glyphs loaded and at least a row tall;
    - dark-mode contrast, and no edge in light mode;
    - the popup as the screen alone;
    - the language filter and the English name.
- Verified: fmt, clippy, tests (301 unit, 162 integration), browser check all passed.
- Assumptions:
  - "Negotiated" means offered by the server in our session: we still refuse every option but MSSP (as /about says), so nothing more is negotiated.
  - Bold box glyphs are synthesized from weight 500.
  - The descriptions themselves are added after deploy, in batches (`seed/editorial-*.csv`).
- **Deployed 2026-12-27** (backup `/root/ttyd-backups/ttyd-before-0.3.6-20261227T132613Z.sqlite`; migration 15; 340 MSSP languages normalized on start).
- **Editorial batches 01–06 applied in production:** 64 descriptions (the top 50 by players, plus Aardwolf, Achaea, SDF, tilde.town, NetHack (alt.org), Telehack, Blinkenlights, ssh-chat, Devzat and the five BBSes with the best uptime) and 24 English names; both owner-written descriptions kept.
  - Sources: the servers' own sites, MSSP and greetings (our app page records them), Wikipedia (Telehack), telnetbbsguide (Black Flag, Electronic Chicken, Distortion), mudstats (Penultimate Destination).
  - Listings with only greeting/MSSP facts are listed in the session report for checking by hand.

## 0.3.5 — Static counts, capitalized kinds, never-blank cells, write transactions (2026-12-27)

- **Static counts** (D52, no migration):
  - `db::listing` computes `players_static` per row from `player_samples`: at least `STATIC_MIN_SAMPLES` (90) in `STATIC_WINDOW_SECS` (48 h), covering `STATIC_MIN_SPAN_SECS` (47 h), `MIN = MAX > 0`. Raised from 20 samples at your request.
  - Production check before deploy (2026-12-27 ~11:30 UTC): no listing qualifies. The longest histories have 100 samples over 47.7 h, and none is constant. 35 seeded listings have been constant for their ~14 h so far (時空幻境 at 53, Midgard 11, Rites of Passage 10, …). They qualify from about 2026-12-28 20:40 UTC only if they still haven't changed.
  - `ListingRow::live_players()` is the count that counts. It's used by totals, the players sort, Busiest now, badges, JSON-LD and the app sentence. `players` is still what the row shows.
  - Display: `.pl.ps` and `.sl .ps` in `--fg-3` with the `STATIC_HINT` title and screen-reader text. `/api/status.json` carries `players_static`, and app.js toggles the class and title on refresh. `/listings.json` has `players_static`.
  - `DIRECTORY_PLAYERS_SQL` leaves out apps static at the end of the day; a unit test keeps its literal numbers in step with the constants.
  - Terminal: the list's online column leaves static counts out; the app view says "(unchanged for 48 hours, may not be live)".
  - Fixture: Bramblewood MUCK (71) is static, so the fake total is 2,018.
- **Capitalized labels** (D53): `Kind::label`, `Protocol::label`, `Access::label`, `Status::label`.
  - Used in the list's kind column, the app page's Kind line, the filter dropdown text, the Start here fallback note, the feed summary and the terminal.
  - Values, URLs, `data-kind` and JSON are unchanged.
- **Port audit** (no code): see the report in the session. Aardwolf publishes no MSSP on any port (mu*index reads its count from the login banner, which D10 rules out, and D10 stays: D55). ChatMUD was moved 7443 → 7777 in production, where its MSSP answers; it reports players since.
- **No count: "–"** (D55):
  - `players_cell` renders a dimmed `.pl.pn` "–" (aria-hidden) with the `NO_PLAYERS_HINT` title and screen-reader text, for every row without a fresh count, SSH apps included (the old D23 text said "simply empty").
  - app.js `setPlayers` builds the same three cells on refresh.
- **Uptime never blank** (D54):
  - The listing query takes the daily figures for days before today plus today's raw checks (`checks_app_time` index), over the last 30 days. `uptime_days` (1–30) is how many calendar days that covers; `uptime_history` keeps the 24-hour rule.
  - The list cell is the figure with "uptime, N days" for screen readers and the title "Over the last N days" under 30 days, or a dimmed `.ut.un` "new" with `UPTIME_NEW_HINT`.
  - The chart label reads "New · checked for less than a day" (it was "Collecting data" / "No uptime data yet"). The terminal reads "new (<1 day)" or "99.4% (3 days)".
  - `/api/status.json` adds `uptime_days`, and app.js `setUptime` mirrors the cell. The uptime sort already put `None` last.
- **Write transactions** (the flaky `closed_port_is_rejected_with_a_readable_reason`):
  - The cause: `submit` opened a deferred transaction, `unique_slug` read, then the `INSERT` wrote. If the scheduler (running in that test) committed in between, SQLite failed the upgrade at once with `SQLITE_BUSY_SNAPSHOT`, which `busy_timeout` doesn't retry: a 500. Reproduced 1 in 5 full runs of the lib tests.
  - The same could hit a real submission, claim, admin action or probe write on production.
  - Fix: `db::begin_write` (`BEGIN IMMEDIATE`) for all 26 transactions (the 0.3.3 known gap is closed). The new lint `write_lint::transactions_take_the_write_lock_up_front` rejects `.begin()` in `src/`. 0 failures in 30 full runs afterwards.
- **Phone name overlap** (found in the 375 px screenshot, already there before 0.3.5): the name's `line-clamp` with 12 px hit-area padding let a clipped second line show over the tagline. It is now a single `nowrap` line with an ellipsis.
- Tests:
  - new `tests/static_players.rs`: 89 samples, 90 samples over only 44.5 h, exactly 90 over 47 h, recovery, 0 never static, the total and default sort, and the directory daily figures;
  - new `tests/uptime.rs`: no checks and under 24 h are "new", a partial window (daily figures plus today's raw checks, 3 days), the full 30 days (older down days ignored), and the uptime sort putting "new" last;
  - `ssh_apps_never_show_players`, `uptime_needs_24_hours_of_checks`, `under_a_day_is_new` and the app page test now expect "–" and "new" (the wording changed at your request);
  - unit tests for totals and sort, and the SQL-constant sync;
  - snapshots and the asserts for the fixture total and `Kind Pubnix:` updated for the intended changes;
  - browser checks for dimming in light and dark, the tooltip, the refresh toggling both ways, capitalized kinds and options, the app page, "–" and "new" (server-rendered and after a refresh), and no blank Online or Uptime cell in any row.
- Verified: fmt, clippy, tests (292 unit, 159 integration; lib tests 30 times in a row with no failure), browser check all passed. Seen: `1280-light.png`, `375-light.png`.
- Assumptions:
  - "Listings without MSSP" includes SSH apps, which can't have MSSP: they show "–" too, never a number.
  - The day boundary is UTC, as for every daily figure; "N days" counts calendar days with checks, today included.
  - The directory-wide daily figures use the same static rule at the end of each day.

## 0.3.4 — Players-first sort, greetings in other charsets (2026-12-27)

Your report: some listings show no uptime; Chinese greetings render as garbage; the default sort should be players for now.

- **Missing uptime: not a bug.** Uptime shows once an app's first check is 24 h old (design tweak, `UPTIME_MIN_HISTORY_SECS`); before that the row is empty and the page says "Collecting data". 854 of 968 live listings were imported 2026-12-26 20:36–20:40 UTC and get their uptime from ~20:40 UTC on the 27th.
- **Default sort: players online** (D50). `Sort::Players` is the default and first in `Sort::ALL` (app.js takes the first as the default); `?sort=popular` (the Likes header) keeps D25's order. The terminal list is unchanged (popular). Tests that asserted the old default now assert the new one (unit, route and browser checks).
- **Greeting charsets** (D51, migration 0014 `apps.charset`):
  - `preview::Charset` (GBK as GB18030, Big5, EUC-KR, Latin-1 as Windows-1252, CP437) via `encoding_rs`; `decode_as`: UTF-8 when valid, else the charset, else CP437.
  - `db::preview::charset_for`: this probe's MSSP `CHARSET`, else the last stored, else `apps.charset` (a declared UTF-8 doesn't decide).
  - Wide characters take two columns in the 80×25 grid (`Cell.cont`); on a CJK screen every non-ASCII character does. `from_body` budgets 80 columns by width. The HTML puts each in `span.w` (`display: inline-block; width: 2ch`), and doubles `─ ━ ═` in it so rules stay lines.
  - `scripts/seed_from_sources.mjs` also writes `OUT.charsets.sql`: mu*index's charset for 110 seeded rows (45 latin1, 20 big5, 20 euc-kr, 19 gbk, 6 cp437).
  - Fixture: Red Dust has a Chinese greeting; the browser check measures every `span.w` as two columns at 375 and 1280.
- Verified: fmt, clippy, tests (290 unit, 149 integration), browser check 629 passed. Seen: `1280-cjk-greeting.png`.
- Assumptions: byte patterns can't tell GBK from Big5 from CP437 art, so only a declared or recorded charset changes decoding (no guessing). Greeting versions archived before 0.3.4 for those apps were decoded as CP437 and are deleted on deploy; they're recaptured within the meta interval.

## 0.3.3 — Import while the server runs (2026-12-26)

- The first production import (0.3.2) stopped after 11 rows: `database is locked` (SQLITE_BUSY / BUSY_SNAPSHOT, 517). Each row's transaction read (slug check) and then wrote; when the running server committed a probe result in between, SQLite couldn't upgrade the read transaction and failed at once instead of waiting out the 5 s busy timeout. The import's transaction now starts with `BEGIN IMMEDIATE` (takes the write lock first, so it waits). The 11 rows committed before the error stayed (verifying); the rerun reports them as duplicates.
- Test `import_runs_while_the_server_writes`: 40 rows imported while another connection writes continuously. Without the fix it fails 3/3 with the production error.
- fmt, clippy, tests: 286 unit, 148 integration. `web::flow_tests::closed_port_is_rejected_with_a_readable_reason` (a real-network test, ~6 s) failed once in a full parallel run and passed 3/3 alone and on the rerun: timing-sensitive under load, unrelated to this change; noted, not changed.
- Known gap: 25 other read-then-write transactions in the server (claims, admin, apps, submit, probe, users, identity, preview) are still deferred. Inside one process they could hit the same conflict; production has never logged it since launch (journal checked 2026-12-26). Worth `BEGIN IMMEDIATE` there too in a later release.

## 0.3.2 — Seed from mu*index and LociTerm (2026-12-26)

Both creators gave you permission; mu*index's catalogue is CC BY 4.0 (attribution "MUIndex"). Your decisions: import adult-flagged games too, import everything (verification filters), credit on /about, the export and llms.txt; remove duplicates from both lists; research hostname-only entries by hand before including them; call it "mu*index" (D49).

### What exists
- `scripts/seed_from_sources.mjs <games.json> <telnetsupport.json> <listings.json> OUT [research.csv]`: writes `OUT` and `OUT.report.txt` (every merge and skip with its reason). Makes no network requests (inputs are downloaded first).
  - 1,323 candidates (mu*index 1,062 games, LociTerm 269 servers, 7 WebSocket-only left out) → 279 merged duplicates, 71 already listed, 966 rows.
  - Duplicate rules: same address; same domain *and* port *and* name (aresmush.com, mud.de, godwars.net host different games); same normalized name (any script: Cyrillic, Hangul, CJK); a hostname-only name matching a real one ("aardwolf.org" ~ Aardwolf).
  - No usable name (a hostname, an IP, "Mygame", CoffeeMud's "Unnamed_CM_…"/"Your Muds Name…"): researched by hand (MSSP via `ttyd mssp` from the VPS, the welcome screen read from the VPS with nothing sent, the website's title). 19 included with confirmed names, the rest skipped with reasons in `seed/research-hostnames.csv` (already listed over SSH, duplicates, no stable address, unconfirmed name, unconfigured CoffeeMud installs).
  - One address per game: plain telnet when there is one, a TLS port in `terminal_notes`. Homepages only when they're real URLs (CoffeeMud's `http:///` isn't).
- `seed/muindex-lociterm.csv` (966 rows: 955 mud, 8 bbs, 3 app) and its report.
- `ttyd import`: optional `source` column (validated), stored in `apps.import_source` (migration 0013), shown as "Imported from" on the admin app page (`pages::admin::AppDetails`).
- Page cache: logged-out `/`, `/muds`, `/bbs`, `/apps`, `/pubnix` without a query are stored as finished HTML and gzip bytes per listing (≤ 30 s), served directly (`Content-Encoding: gzip`, `Vary: Cookie, Accept-Encoding`, ETag/304). Measured with 1,068 real rows locally: 1.6 ms p50 / 2.2 ms p95, from 20 / 22 ms. Logged-in viewers and queries still render per request.
- Credit (`findability::SEED_CREDIT`) on /about, in `/listings.json` (`credits`) and `/llms.txt`.

### Verified
- fmt, clippy, tests: 286 unit, 147 integration. New: the source column (stored, validated, optional), every row of the seed file valid with a source, cached pages (gzip and plain are the same page, ETag/304, gzip refusal, categories separate, queries not cached), the credit in all three places. Browser check: 622 passed.
- A local trial import of the seed into a scratch DB: 958 created, 1 duplicate, 7 invalid (hostnames that no longer resolve).

### Assumptions
- `access` is `open` for every seeded row (neither source says); owners can correct it.
- Adult games are listed like any other (your call); there is no adult filter.
- The home page is 68 KB gzipped / 860 KB raw at ~1,070 rows: the budget is now ≤ 80 KB at 1,000 (SPEC §12.10).

## 0.3.1 — MSSP snapshot fix, backup failure alert (2026-12-26)

### Why
- **MSSP snapshots** grew ~30× faster than estimated after the 0.3.0 deploy: 627 rows in two days (~110 MB a year). Seven MUDs (Aetolia, MUME, Medievia, Materia Magica, StickMUD, Legends of the Jedi, Dark Wizardry) report live world counters and game clocks (AREAS, MOBILES, ROOMS, OBJECTS, HELPFILES, GAME DAY, GAME HOUR) that change nearly every poll; the 0.3.0 name rule (PLAYERS, TIME) missed them.
- **Backups** (2026-12-26 check): Litestream worked; the nightly layer had never run (unit called `/usr/bin/runuser`, no `offsite` rclone remote, R2 vs old rclone `HEAD ?versionId=` 501). Fixed on the server the same day (README "Backups"); nothing would have told you if a layer broke.

### What exists
- `db::identity::numeric` and the fingerprint rule `fp_version` 2: variables whose values are only numbers ("101199", "1,284", "2.5", "06:42") never make a new snapshot; text ("ROM 2.4") still does. Migration 0012 adds `fp_version`; `rekey_mssp` merges the 0.3.0 rows once on start (inside `db::migrate_with_backup`, after the pre-migration backup): earliest row kept (data as first seen), latest `last_seen`. A no-op on later starts.
- `deploy/systemd/ttyd-backup.service`: commands without paths (runuser is in /usr/sbin); after the snapshot and the off-site copy, the latest Litestream replica is restored from the bucket into a temp dir and checked (`ttyd check --max-age 3600`: intact and ≤ 1 h behind), then `backups/verified` is touched. Any failure stops the job before the marker.
- `/healthz` with `TTYD_BACKUP_MAX_AGE_HOURS` (30 on the server): `; backups verified Nh ago`, or 503 `backups not verified for Nh (allowed 30h)` / `backups never verified`. `?backup=skip` leaves it out; `update.sh` uses that, so a backup problem can't roll back an upgrade (its test's fake curl matches the query).
- `ttyd check <file> --max-age SECS`. `config.backup_marker` (from `TTYD_DB_PATH`, so web code never touches `config.db_path`: the write lint).

### Verified
- fmt, clippy, tests: 286 unit, 143 integration. New: live counters and game clocks make no snapshots (text still does); 0.3.0 rows merge once (earliest kept, latest last_seen, other apps untouched, a second run is a no-op); numeric values; `/healthz` with no setting, never verified, `?backup=skip`, fresh, 29 h, 31 h, and a bad setting; `ttyd check --max-age` on a stale copy.

### Assumptions
- A purely numeric variable that changes rarely (PORT, CREATED, MINIMUM AGE) no longer starts a snapshot either; its value stays as first seen in the snapshot's data. Acceptable: the listing's endpoint is tracked anyway.
- 30 h: the job runs 03:15 UTC (+ up to 15 min); one missed night alerts by ~09:30 UTC the next day.

## 0.3.0 — History kept forever, history chart, greetings (2026-12-24)

### How we got here
- v0.2.0 (D44–D47 of that time: styling and history work) was tagged and pushed, then reverted at your request. Neither the tag nor the release was deleted or force-pushed. Local `main` was reset to `378ca0a` (the v0.2.0 commit), then one commit (`6bf8d1e`) restored the tree of `3339f2a` exactly. `backup/d44-d47-0.2.0` keeps the old work. 0.3.0 is built on top, so pushing `main` is a normal fast-forward.
- 0.3.0 reuses the numbers D44–D47 for its own decisions (SPEC §22 says so). Code comments saying "D46" mean the 0.3.0 greeting previews.
- Production has only ever run the first release (0.1.0, migrations 1–8). 0.3.0 adds migrations 0009 (history) and 0010 (greetings).

### What exists
1. **History kept forever (D44):**
   - `daily_uptime` is never pruned.
   - New `players_daily` (samples, sum, min, max per app and UTC day; no peak time).
   - `checks` and `player_samples` are kept 7 days (`db::probe::RAW_DAYS`).
   - The hourly rebuild covers yesterday and today, plus days in the 7-day window that have raw rows but no daily rows (gap fill). After a start, the first run rebuilds every complete day.
   - Only complete days are rebuilt, and a rebuild never lowers a stored day (`WHERE excluded.x >= x`).
   - Migration 0009 backfills from the samples that exist.
   - The privacy page and SPEC §4 and §6.1 are updated.
2. **History chart (D45):**
   - `domain/range.rs` (pure bucketing), `db/chart.rs` (one statement), `web/chart.rs` (the old strip and sparkline elements and classes).
   - The `/a/<slug>/chart?range=` endpoint, `?range=` on the app page, and the in-place swap and hover readout in `app.js`.
3. **Greeting previews (D46):**
   - Capture in the meta probe (`probe_with_capture`, 4 s, 64 KB, nothing sent but telnet refusals; nothing at all for tcp).
   - `preview.rs` (80×25 screen, colours, CP437, `to_ansi`, `fingerprint`), `db/preview.rs` (latest capture, opt-out, hide, what a page shows), `web/preview.rs` (block, `/previews.json`).
   - The popup in `app.js` (prefetched once, instant, keyboard focus, Esc/blur/scroll).
   - Owner on/off in the owner settings and admin hide/show, both audited.
   - `/about`, `/about/crawler` and `/privacy` text.
4. **Greeting versions (D47), simplified at your request before release (2026-12-24):**
   - Only `greeting_versions` (`db/greeting.rs`): the fingerprint ignores numbers; a match updates `last_seen`, `times_seen` and the content; a new fingerprint is stored at once, up to 50 per app; past the cap, matches still update and nothing new is stored. Content is zstd-compressed ANSI.
   - No public history UI, and the site never reads the archive. What a listing shows is always the latest successful capture (`app_previews`), stored as a version or not (past the cap). On a dormant listing it's captioned "Greeting · last seen 2026-12-05" (`db::preview::for_page`). Empty captures no longer delete it: like failed and truncated ones, they're ignored (your original rule).
   - Removed, not kept unused: `greeting_changes`, `greeting_state`, the two-capture debounce, rotation detection, the "Greeting history" list, `?greeting=`, its CSS, the fixture history, the archive lookup and its index, and their tests. Migration 0010 was edited in place (it was never deployed).
5. **Probe history and change log (D48, migration 0011):**
   - `mssp_snapshots`: every MSSP reading, deduplicated on a SHA-256 of the set without PLAYERS, UPTIME and names containing PLAYERS or TIME; `data` is the full set as first seen; repeats update `last_seen` (`db::identity::record_mssp`, inside `record_meta`'s transaction).
   - `app_reboots`: each distinct MSSP boot time (2000-01-01 … now + 5 min; within 2 minutes of the latest is the same boot). The migration seeds it from `app_meta.reported_uptime`.
   - `app_identity`: telnet options the server offered on every meta session (`mssp::probe_full`, names like GMCP, MCCP2, MSSP, NAWS); for SSH apps, once a day, the version line and host key fingerprint from a key-exchange-only read (`probe/ssh_identity.rs`, reusing the claim check's ident reader through `net_guard`; no authentication at all).
   - "Host key · Changed <date>" in the listing's meta list (existing `dt`/`dd`) for 30 days after a key of the same algorithm changed.
   - `directory_daily`: players average and busiest hour per day (rebuilt with the other daily tables, peak never shrinks) and today's live listings and up count, snapshot by each hourly run.
   - `listing_changes`: name, host, port, kind, description edits with old, new, when, who (`apps::update_fields`, the only path that edits them), shown in a "Changes" section on the admin app page (`ol.audit`, like the audit log).
   - `/about/crawler` and `/privacy` describe it all; the privacy test checks the new lines.
6. Fixture: a down or dormant fake app's chart now shows its outage (and no players while down).
7. Also:
   - Permissions-Policy without `interest-cohort` / `browsing-topics` (browsers log errors for them).
   - The chart's hidden table sits in a `div.sr` (a table can't shrink to 1 px, so it widened phones).
   - `.spark-row` wraps on narrow screens.

### Verified
- `cargo fmt`, `cargo clippy --all-targets -D warnings` and `cargo test` all pass: 284 unit, 140 integration.
- Tests you asked for:
  - daily rows survive pruning;
  - the rebuild is idempotent and never shrinks a finished day;
  - gap fill after downtime;
  - the migration backfills from production's version 8;
  - range bucketing with weekly averages from sums;
  - empty ranges are hidden;
  - the no-JS range links;
  - fingerprints ignore digit-only changes;
  - failed, empty and truncated captures are ignored;
  - the 50-version cap (and matches past it still update `last_seen`);
  - a dead (dormant) listing shows its last stored greeting, dated, and honours hide and opt-out;
  - an app at 50 versions captures a new screen, goes dormant, and shows the new screen;
  - MSSP dedupe (players, uptime, peak players don't count; a real change does; deleted with the listing);
  - reboot detection (clock drift is the same boot, a later boot is a reboot, nonsense UPTIME ignored);
  - identity values kept once each, sanitized; telnet options read from a fake MUD;
  - the SSH identity read against a real russh server: version and Ed25519 key, zero authentication attempts;
  - host key change display (first key and an added key type aren't changes; shown on page and row; gone after 30 days; never on telnet apps);
  - `directory_daily` values, the snapshot, the peak never shrinking;
  - the change log (only changed fields, who, admin-only, survives account deletion without the login);
  - the dormant fixture chart is all down;
  - opt-out deletes and hide keeps;
  - previews are not in the list HTML and are fetched once;
  - the privacy text matches the constants.
- Also: the chart query uses indexes only (`EXPLAIN QUERY PLAN`).
- `scripts/browser_check.mjs` on the fake-data server: all 622 checks pass at 320–1280 px, light and dark. New checks:
  - the no-JS 7d chart;
  - the in-place 30d swap with the URL and focus following;
  - the hover readout and its restore;
  - the popup shows at once (opacity 1, transition 0 s) with the `?` list's surface;
  - no request on hover;
  - Esc, focus and blur;
  - no greeting history anywhere; the dormant fixture (Old Gods MUSH) shows "Greeting · last seen <date>" and a chart with the outage at 375 and 1280 without overflow;
  - "Host key · Changed <date>" on the SSH fixture (chess-at-midnight) at 375 and 1280.
- Screenshots looked at: `1280-greeting-popup.png`, `1280-greeting-dormant.png`, `1280-history-chart.png`, `1280-host-key.png`.

### Assumptions
- An admin hide doesn't stop capture (versions keep being stored, so a later "show" is current).
- "Truncated" means the 64 KB cap was reached. A capture that is merely cut off by the 4 s window counts as the screen.
- "Permanently down" means the `dormant` state (§5: down for more than 14 days, or set dormant by the owner). Before that, a down app shows its latest capture as before. If it comes back, it is live again and shows the latest capture.
- "Anything else that changes every poll" in MSSP is a name rule (contains PLAYERS or TIME), not detection. A MUD that reports, say, a changing object count every poll would make a snapshot per change; nothing caps that yet (see storage).
- Telnet options are the ones the server *offered* (`WILL`/`DO`); we refuse all but MSSP, so nothing more is negotiated. Offers made after an MSSP reply ends a session aren't seen.
- The SSH identity read has no owner opt-out of its own (no new UI): it's one connection a day, like a liveness check plus key exchange. `/about/crawler` says what it does.
- A host key change counts only against an earlier key of the same algorithm (an added key type isn't a change). One sighting is enough; no debounce.
- `directory_daily.listings`/`up` are snapshots (they can't be rebuilt later), so days before 0.3.0 have them NULL; the players columns come from the daily tables and the 7-day raw window.
- Change log "who" is the logged-in editor (owner, submitter or admin). There is no other edit path (the importer never edits existing rows).
- The backfilled day of migration 0009 can be partial (the raw rows only reach back 48 hours in 0.1.0). Later rebuilds only ever add to it.
- The stored ANSI round-trips to the same screen, except bold reverse video on one of the 8 basic colours, which comes back one shade brighter.
- The greeting panel keeps the terminal's own colours (`--tp-bg`/`--tp-fg` and the 256-colour palette from the reverted work). That is the app's content, not site styling. Everything around it (caption, popup surface) uses existing components.
- `/previews.json` over its limit (600/IP/hour) is a plain 429. The list then just shows no popups.

### Not built (said plainly)
- Owner-pasted previews (backlog item 2) and the greeting in the terminal details view.
- The popup is desktop-only (hover-capable pointer). Phones see the greeting in the expanded row.
- Nothing displays MSSP snapshots, reboots, telnet options, SSH versions or `directory_daily` yet (as asked: stored only). The change log is admin-only.

### Expected storage at 500 apps
- **`daily_uptime`:** about 500 × 365 = 183k rows a year, about 8–9 MB a year.
- **`players_daily`:** MSSP apps only (about 150 of 500): about 55k rows, about 2–3 MB a year; under 8 MB even if all 500 reported.
- **Greetings:** about 300 of 500 apps are telnet or tcp.
  - Measured: the fixture screens are 386–886 bytes as ANSI and 194–379 bytes compressed. Real banners with ANSI art run maybe 1–4 KB, so about 0.3–1.5 KB compressed.
  - A stable app gains a few versions a year: 300 × 3 × about 1 KB ≈ 1 MB a year.
  - A rotating banner fills its 50 at once (every variant is a version now): 50 × 1.5 KB ≈ 75 KB per app, then stops growing; 20 rotating apps ≈ 1.5 MB in total.
  - `app_previews` stays at about 1 MB (one row per app).
- **D48, all together about 4 MB a year:**
  - `mssp_snapshots`: about 150 MSSP apps × a set of 1–3 KB. Stable sets change on updates, a handful of times a year: 150 × 10 × 2 KB ≈ 3 MB a year. Risk: a MUD whose set changes every poll in a field the name rule misses would add up to ~1 MB a year on its own (daily-ish changes × 2 KB … every poll would be far more); worth a look after a month.
  - `app_reboots`: 150 × ~50 boots a year × ~40 B ≈ 0.3 MB a year.
  - `app_identity`: ~500 apps × a few new values a year (upgrades, key changes) × ~100 B ≈ 0.2 MB a year; repeats only update `last_seen`.
  - `directory_daily`: 365 rows × ~40 B ≈ 15 KB a year.
  - `listing_changes`: maybe 1,000 edits a year × 100 B–4 KB (descriptions are the big ones) ≈ 0.1–1 MB a year.
- **Total:** roughly 16–19 MB in the first year, then about 14–16 MB a year, mostly `daily_uptime`. The raw tables stay flat (7 days). Writes: one extra `UPDATE` per MSSP poll and per meta session, one SSH read per SSH app a day.

### Deploy steps (0.1.0 → 0.3.0)
1. **Check production first** (on the server):
   - `ttyd --version` must show 0.1.0.
   - `sudo sqlite3 /var/lib/ttyd/ttyd.sqlite "SELECT version, success FROM _sqlx_migrations ORDER BY version"` must list 1–8, all `1`.
   - If anything else shows (a 9, 10 or 11 from the reverted 0.2.0), stop: those checksums don't match 0.3.0's migrations.
2. **Push (yours to confirm):** `git push origin main` (a fast-forward from `378ca0a`), then `git push origin v0.3.0`. Wait for the Release workflow: both tarballs and the checksums.
3. **Install:** `sudo bash /usr/share/ttyd/deploy/update.sh 0.3.0` (README "Upgrading"; if that copy is missing, fetch `deploy/update.sh` from the `v0.3.0` tag as in the README's first install). The new `ttyd` backs up the database before migrating (`pre-migrate-11`), applies 0009, 0010 and 0011, runs the health check and rolls back by itself on failure.
4. **Smoke check:**
   - `/healthz` answers `ok`, and `ttyd --version` shows 0.3.0.
   - An app page shows the chart with 24h; 7d appears once there is more than a day of data.
   - `/privacy` shows "7 days".
   - After about a day, `SELECT COUNT(*) FROM app_previews` is above 0 and a telnet MUD's row shows the popup.
   - `greeting_versions` has rows after the first captures, too (no waiting period).
5. **Local dev database:** `./data/ttyd.sqlite` may have the reverted 0.2.0's migrations 9–11 applied, which won't match. Delete it and run `cargo run -- init` (or `migrate`) and `import` again.

## Spec changes log

- **2026-12-24, 0.3.0:**
  - §4: `daily_uptime` forever, `players_daily`, the rebuild rules, `player_samples` 7 days, the greeting tables and columns, and the deletes list.
  - §4 (D48): `mssp_snapshots`, `app_reboots`, `app_identity`, `apps.identity_tried_at`, `directory_daily`, `listing_changes`.
  - §6.1: the hourly line and SSH meta job. §6.3: snapshots, reboots, telnet options. §6.4: crawler mention. §6.5 (new): greeting capture and stored versions (simplified the same day: no change log, debounce, rotation detection or history UI; the site always shows the latest capture). §6.6 (new): SSH identity and the host-key notice.
  - §12.6 item 5: the host-key line. §15: crawler and retention lines. §16: the admin change log. §22: D48.
  - §12.1: the chart and `/previews.json` routes.
  - §12.6: item 2 (history chart), item 3 (greeting preview, and a dormant listing's last stored greeting).
  - §12.8: the greeting popup.
  - §14.1: greetings as a sanitize source. §14.3: the previews bucket. §15: the crawler and retention lines. §16: admin greeting hide.
  - Backlog: Text previews status. §22: D44–D47.

- **2026-12-07, during M9.7 review:**
  - §12.9: the < 400 px rules, and the home page hides the terminal line below 360 px.
  - §19: the database is never created implicitly in prod (`ttyd init`, exit 78, the empty-database warning).
  - §19: tests and dev tools write only to their temp dirs or to explicit paths.

- **2026-12-06, M9.7:**
  - §3.4: `TTYD_INDEXNOW_KEY`.
  - §12.1: `/muds`, `/bbs`, `/apps`, `/pubnix`, `/stats`, `/guides`, `/guides/<slug>`, `/<key>.txt`.
  - §21: the M9.7 entry.
  - D40: marked built, with the as-built details (no `/other`, the redirect, the sentence wording, description precedence, IndexNow behaviour, phone layout).
  - D41 (new): the newcomer guides and the "Try one now" rule.

- **2026-12-06, design tweak and findability plan:**
  - §12.3: Geist Mono (D39), `--fg-2` one step stronger.
  - §12.4: the Start here grid.
  - §12.5: empty likes at zero; 30-day uptime only after 24 hours of checks.
  - D40: the D35 extension (category pages, generated first sentence, `/stats`, IndexNow), recorded and planned for after M9.6.

- **2026-12-06, M9.5 and M9.6:**
  - §17: the optional `terminal_notes` column, and the seed is now the 110-row launch seed.
  - D38 (M9.6 scope, recorded as you asked; not built): raw TCP apps via `nc`; kind `ssh-app` → `app`.

- **2026-12-06, post-v1 backlog (your request):** "Text previews" (automatic first-screen capture for telnet apps, and owner-pasted 80×24 text) added after §21, not scheduled. D37: no image uploads.

- **2026-12-06, M9 (D36, your answers to plan points 1–6 and your changes):**
  - §15: no access log; the backup retention promise.
  - §18: the counters replace an access log.
  - §19: bookworm-slim, Compose port mapping, Litestream and the three backup layers, the host key, uptime monitoring.
  - §12.1: `/privacy`.
  - §12.11: the list is a plain list, with `aria-current` for the active sort.

- **2026-12-06, findability (D35, your answers; built in M9):**
  - §12.1: `/sitemap.xml`, `/robots.txt`, `/llms.txt`, `/listings.json`.
  - §21 M9: findability scope and acceptance criteria.
  - CLAUDE.md: the JSON-LD exception to "no inline scripts".
  - Licence: CC BY 4.0, with a consent line on the submit and edit forms.

- **2026-12-06, M8 (D34, your answers to plan points 1–8, with your changes to 5 and 6):**
  - §4: `apps.dormant_by_owner`; the three claim row states.
  - §5: an owner-set dormant state isn't revived by a check.
  - §8 "Editing": ownership follows the proof on endpoint changes, with the warning text.
  - §9.1: which states can be claimed; owner tokens don't expire while owned; concurrent checks share the endpoint rule.
  - §9.2: `TTY_DIRECTORY_VERIFY` accepts the bare token or the full line.
  - §9.3: due transfers re-check both sides; ssh-banner without RSA.
  - §16: unhide sends the app through verification again.
- **2026-12-06, M7 (D33, your answers to points 1–8):**
  - §3.2: hyper over `net_guard`, no reqwest; server-side SQLite sessions.
  - §3.4: the `TTYD_LIMIT_*` variables.
  - §12.4 / §12.6: `@login`, no avatars.
  - §14.2: CSP `img-src 'self'`, the Origin rule, the access token never stored, banned users can log in but not act.
  - §15: avatar not stored.
  - §21: account deletion and IP hashing moved from M9 to M7; the HTTPS client moved from M8 to M7.

- **2026-11-26, M6.5 scope change (D32):**
  - §1.1–1.3: the inclusion rule drops "shared live with other users", and the tagline is "Every live app you can ssh or telnet into."
  - §2.1: new filter. §4: `apps.multi_user`. §8: the form field (built in M7). §12.4: header line, the Filters panel, and Start here (name + note). §13: welcome title and the `m` command. §17: CSV column `multi_user`. §21: milestone M6.5.
  - **Your answers (same day):**
    - the filter is "Multi-user only" (web) and `m` = multi-user only (terminal);
    - §1.3 now admits streaming apps ("something live to experience, interactive or streaming", e.g. towel.blinkenlights.nl) and excludes endpoints that only print static text and disconnect;
    - existing rows default to multi-user;
    - `multi_user` is a required CSV column;
    - a Users line in details only;
    - CLAUDE.md's description line uses the new tagline.

- **2026-11-23, closing M6 (your fixes):**
  - **D31 Start here notes:** `apps.featured_note` in §4 (migration `0004_featured_note.sql`, CHECK ≤ 32 chars, so a note always fits at 80 columns); `ttyd feature … --note` in §3.1; §10 and §13 show the note, falling back to the MSSP genre, then (web only) the kind. The terminal leaves the column empty instead of repeating the kind.
  - **§13:** the details view has separate Kind and Protocol lines, and the status line uses `, ` separators.
  - **Access labels** (§13, used by the web too): "Open: just connect", "Guest login available", "Account required".

- **2026-11-23, M6 (approved choices):** §13 now describes:
  - two-line list rows, with the full connect command on its own line;
  - commands and links never cut;
  - ASCII-folded search;
  - the telnet 200 ms NAWS wait.

- **2026-11-23, M6 planning:** D30 and a rewritten §13 welcome example. It covers:
  - `=`-underlined titles, a blank line before every view, and `[x]` hotkey prompts;
  - the welcome screen fits the terminal height, shows each app once, and shows only up or degraded apps (Back up excepted);
  - details put the connect command directly under the name;
  - shared server-echo line editing;
  - the Back up label units;
  - `r` never repeats the previous pick;
  - `new` paginates the whole week;
  - accepting `none` auth means clients never offer their keys.

- **2026-11-23, M5:**
  - **D28 relative times:** "down for 2 h 10 min", "checked 2 min ago", with the exact UTC time in `<time datetime title>`; no client-side time zones; the terminal is relative only. Applies to §12.6 and §13.
  - **D29:** one static site-wide Open Graph image (`static/og.png`, 1200×630), `twitter:card summary_large_image` on all pages.
  - **§3.1:** CLI gains `feature` and `mssp`.
  - **§11:** while the private-connect toggle is on, the row shows and copies the private form; the server renders both forms.
  - **§12.1:** `/a/<slug>` visibility rules.

- **2026-11-22, after M1 planning:** D14–D21 (`net_guard` split, partial unique index, 2-of-3 verification, CSV only, host normalization, display-time precedence, trusted proxies, ban flag).
- **2026-11-22, during M1 review:** two changes.
  - **D22 "bored dev" / right-now view.** Adds the §1.5 user, the §10 right-now aggregates (`online_total`, `live_count`, Busiest now, Back up, New this week), the new §12.4 line 2, the §13 welcome screen and instant-render target, and a new M6 acceptance criterion. No code yet: the work lands in M3–M6.
  - **D23 MSSP-only, tty.json removed.** Covers §2.1, §3, §4, §6 (old §6.4 deleted, so crawler etiquette is now §6.4), §7, §8, §10, §12, §14.1, §15, §17 and M4. D10 was rewritten. Consequences: SSH apps never show players, random is uniform among up apps, Busiest now needs at least 2 apps, and `players` is optional in the status JSON.
  - **Reconciliation between D22 and D23** (D23 wins):
    - The §13 example's Busiest-now SSH app became a MUD (BatMUD).
    - `r` is uniform, not weighted by players.
    - The `https` claim method keeps its own copy of the fetch rules, which used to point at the deleted §6.4.
  - **Follow-up (same day):** added `status_transitions(app_id, from_status, to_status, at)` to §4 as the source for "Back up" (built in M3 and listed in M3's scope). The CLAUDE.md sanitize rule now reads "form input, MSSP, CSV imports and GitHub profile data".
  - **Code:** migration `0002_drop_app_meta_source.sql` drops `app_meta.source`. I used a new migration rather than editing 0001, so DBs that already ran 0001 (including your local one) upgrade cleanly. I also removed the tty.json mentions in `sanitize.rs` doc comments and added the test `app_meta_is_mssp_only`.
- **2026-11-22, M2 review round:**
  - **D24 directory controls:** kind as text tabs, sorting via the Online / Uptime / Likes column headers, everything else in one "Filters" disclosure.
  - **§12.1:** added `/about/connect` (built in M5).
  - **§12.3:** new type roles, a 15px step, mono at 0.92em, row height ~40px, and `tnum` on numbers only.
  - **§12.4:** header gets Random, the "Also in your terminal" line and the how-to link; status dots hang in the margin.
  - **§12.5:** likes are a number only, players are a number only, the new copy behavior, and sort headers with `aria-sort`.
  - **§10:** `live_count` = every app in state `live`, used everywhere "live apps" appears.
- **2026-11-22, closing M4:** D27 headline rule (§10, §12.4, §13); `up_count` in §10; M8 note for the owner-edit MSSP hint; seed gains 6 MSSP-serving MUDs.
- **2026-11-22, M4:** §3.4 `TTYD_ADMIN_CONTACT` (required in prod); §6.3 PLAYERS outside 0–100,000 ignored and logged; plain-text `MSSP-REQUEST` not used in v1.
- **2026-11-22, closing M3:** D26 typeface (IBM Plex Sans + Mono; §12.3 and §12.10 updated). §6.2 SSH probe skips lines before the identification line (RFC 4253 §4.2).
- **2026-11-22, M3 start:** §3.4 `TTYD_PROBES`; §4 `app_status.tls_note`; §6.2 certificate problems recorded, not failed; §21 HTTPS pinning moved from M3 to M8.
- **2026-11-22, closing M2:** D25 (default sort popular with kind-interleaved ties; §10 now defines all four sorts). §12.4: one-line terminal block on phones. §12.5: phone sort links in the Filters panel; ≥ 4 rows at 375×667.

## M1 — Skeleton & data

**Acceptance:** `ttyd migrate && ttyd import seed/sample.csv --dry-run` prints a correct summary; the real import creates rows; fmt, clippy (`-D warnings`) and test pass. **All met.**

Verified by hand (real DNS, Windows):
- `migrate` → creates `./data/ttyd.sqlite`.
- `import --dry-run` → `10 created, 0 reverify, 0 duplicate, 0 invalid, 0 blocked (dry run: nothing written)`. The DB is opened read-only.
- Real import → the same 10 rows created as `verifying`, `imported = 1`. Re-running gives `10 duplicate`.
- A hostile CSV (`127.0.0.1.nip.io`, `169.254.169.254.nip.io`, `printer.local`, a nonexistent name, `AARDMUD.ORG.` with no port) → 3 blocked, 1 invalid, 1 duplicate, all with plain-language reasons.

Tests: 62 total. That's 51 unit tests, including proptests for `sanitize`, every `net_guard` range and the hostname/port rules, plus host normalization, slugs, validation and config. There are also 10 DB/importer integration tests and 1 `net_guard` lint test.

### What exists
- `src/main.rs`: CLI with `serve` (default), `migrate` and `import <file.csv> [--dry-run]`.
- `src/config.rs`: all §3.4 variables plus `TTYD_TRUSTED_PROXIES` and `TTYD_SELF_IPS`. `serve` fails fast in prod without the session key or GitHub client. Secrets are redacted in `Debug` output.
- `migrations/0001_init.sql`: every §4 table as STRICT, with CHECK constraints mirroring the enums and caps, the partial unique endpoint index (D15), and the cascade / SET NULL rules (§4 Deletes).
- `src/domain/`: the enums (stored as TEXT via `sqlx::Type`), tags, caps, host normalization (D17), slugs and shared field validation (also used by `/submit` in M7).
- `src/sanitize.rs`: `clean_line` and `clean_multiline` for storage and HTML, `for_terminal` (printable ASCII + `\n` only), `to_ascii_lossy`, and length helpers.
- `src/net_guard.rs`: the validation half (D14). This covers the port denylist, hostname rules, resolution through a `Resolve` trait (hickory in prod, fakes in tests), the any-address-blocked rule, embedded-IPv4 forms and self IPs. The result is a `Validated` value with private fields, so only this module can create one.
- `src/db/`: the pool (WAL, `foreign_keys=ON`, busy timeout), migrations, a migrated-schema check, and app queries.
- `src/import.rs`: the §17 pipeline including re-verify (D16), duplicate detection within the file, and an ASCII summary.
- `tests/net_guard_lint.rs`: fails if connection or HTTP-client APIs appear outside `src/net_guard.rs` (SPEC §7).

## M2 — Directory page & design system

**Acceptance:** looks right at 375 / 768 / 1280 px in light and dark; no horizontal scroll; keyboard shortcuts work; no JS console errors; works with JS disabled. **Met.** Hand check passed 2026-11-22, then the review round (design, header, typography) was applied and re-verified.

### Verified
- `cargo fmt --check`, `cargo clippy --all-targets -D warnings` and `cargo test` pass: **102 tests** (75 unit, 27 integration).
- **Client/server parity** (`tests/client_parity.rs`): 24 queries (search incl. composed vs decomposed Unicode, every filter, invalid values, repeated keys, all sorts, dormant). The client core in `static/app.js`, run in Node over the server-rendered default page, shows exactly the same apps in the same order as the server for each query. Allowed values come from the rendered controls (kind tabs, selects, `data-sorts`), never a second list in JS. The test fails if Node is missing (unless `TTYD_SKIP_NODE_TESTS=1`).
- **Browser check** (`node scripts/browser_check.mjs <url> <out>`, headless Edge with real device emulation, touch emulation on phones): **105 checks, all pass on both the debug build (assets from disk) and the release build (embedded, fingerprinted, `immutable`; font URLs inside the CSS rewritten).** They cover:
  - no horizontal overflow, correct background, webfonts loaded, no console errors / CSP violations at 375/768/1280 × light/dark;
  - one exact left edge for wordmark, header sentence and names; the status dot hangs in the margin and stays on screen;
  - the list starts in the first viewport at 375×667 (y=401), 768×1024 (y=177), 1280×800 (y=177);
  - copy: label hidden until row hover and no bordered button on hover devices; visible 44 px buttons on touch; clicking the command text copies; terminal-line commands copy; "Copied" for 1.2 s; screen-reader announcement;
  - kind tabs, Likes/Uptime/Online headers (`aria-sort` + indicator follow), Filters disclosure with active count, Include dormant, URL kept in sync;
  - `/`, `j`, `k`, `c`, `?`, `Esc`; shortcuts ignored while typing;
  - JS disabled: tabs and sort headers are real links that filter/sort server-side, Apply works, commands are plain selectable text (not fake buttons), shortcut hint hidden;
  - the §12.3 type roles (sizes, weights, colours), 0.92em mono, ~40 px rows, no stylistic features on UI text, tabular digits in numeric cells.
- **Fonts:** `python scripts/check_fonts.py` checks that required features survived subsetting, that the UI's glyphs (… · ↓ −) exist, and that digits are tabular (Plex: by default, all 600 units).
- **Page weight:** `/` at 500 rows is 486 KB raw / **19 KB gzipped** (budget 60 KB). Optimistic: the 500 rows are the ~45 fixture rows repeated, which compresses unusually well. M9 re-measures with real data.

### What exists
- `src/web/`: axum router; CSP and security headers on every response (HSTS in prod); gzip; HTML `no-cache` + ETag/304; `/healthz` (DB check only); HTML 404 page.
- `src/web/assets.rs`: debug builds read `static/` from disk on every request (`no-cache`); release builds embed and fingerprint (`immutable`, 1 year), rewriting `/static/...` references inside CSS to fingerprinted URLs. Only manifest files are served.
- `src/web/pages/`: maud templates (`layout.rs`, `directory.rs`). The server renders **all** rows in the requested order and marks non-matching ones `hidden`; each row carries `data-q` (search haystack) and `data-o` (rank under each sort).
- `src/domain/listing.rs`: query parsing, the matching rule, the four sorts (default per D23; down apps last in every sort), ranks, header totals. `src/domain/connect.rs`: §11 commands. `src/domain/text.rs`: number/time/date formatting.
- `src/db/listing.rs`: one query for the listing (fresh MSSP players only, eligible likes, 30-day uptime, D20 ban visibility).
- `src/dev_fixture.rs`: `TTYD_DEV_FAKE_DATA=1` (or `=500`), in memory only, refused in prod.
- `static/app.css` (hand-written, one file), `static/app.js` (vanilla, one file), `static/fonts/` (subset IBM Plex Sans 400–600 and IBM Plex Mono 400–500, variable, with the OFL license), `static/favicon.svg`.
- `scripts/check_fonts.py`, `scripts/browser_check.mjs`, `tests/js/parity.cjs`: dev tooling (not shipped).

### Design decisions you should know about
- **One grid template, subgrid all the way down** (`.dir` → `.head` / `.list` → `.row`). Column widths are fixed tracks except the name column (`1fr`); the kind column drops at < 1024 px; < 720 px switches to the three-line stack.
- **Hanging status dots:** the list grid starts 32 px left of the content edge (16 px dot track, which includes the row's 8 px subgrid padding, + 16 px gap), so names sit exactly on the edge shared with the wordmark and header sentence. On phones the dot is absolutely positioned in the gutter. Gutter: 20 px < 720 px, 32 px above.
- **Tabular numerals on numeric cells only** (§12.3): with Inter, `tnum` also widened spaces and punctuation. Plex digits are tabular by default and it has no `tnum` feature, so this is now belt and braces.
- **Status = colour + shape:** up ● circle, degraded ▲ triangle, down ■ square, unknown ○ ring. Likes no longer use ▲.
- **Contrast tokens** (approved): `--fg-3` light `#6e727a`, dark `#7d8189`; `--edge` for control borders; `--line` lightened to `#f1f1f3` / `#17181b`.
- **Typeface swap points:** `--font-ui`, `--font-ui-features` (`normal` for Plex) and `--font-mono` in `:root`, plus the `@font-face` rules and their measured fallback metrics.
- **Copy target:** a `span.cmd` holding the command and a decorative "Copy" label. app.js turns it into `role="button"` (tabindex, Enter/Space, aria-label "Copy: …"); without JS it stays plain selectable text. Hover devices: label only on row hover/focus. Touch (`hover: none`): bordered 44 px button. "Copied" is also announced via an `aria-live` region.
- **The list has ARIA table roles** (`table` / `row` / `columnheader` / `rowheader` / `cell` on the existing `ul`/`li`/`span` markup), so `aria-sort` on the sort headers is valid. The visual layout is unchanged.
- **Mobile sorting:** the header row becomes a compact "Sort: Online · Uptime · Likes" line (the column headers themselves), since columns don't exist in the stacked layout.

### Choices
1. **Row hairlines:** light hairline (`--line` `#f1f1f3` / `#17181b`). Decided.
2. **Default sort:** popular with kind-interleaved ties (D25, §10). Decided. Result with the fixture: 8 SSH apps above the fold at 1280×800, 11 at 768×1024, 2 at 375×667.
3. **Typeface: IBM Plex Sans + IBM Plex Mono** (D26), chosen from `screenshots/fonts/`. Variable fonts subset to latin + latin-ext with all features kept: Plex Sans weights 400–600 (width axis pinned at 100), 58 KB; Plex Mono 400–500, 34 KB. That's 92 KB preloaded, down from 137 KB. `cv11`/`ss01` dropped (Inter-only). Inter, JetBrains Mono, their licenses and the Geist subsets are removed. Fallback metrics were measured with fonttools against Arial / Courier New (sans: size-adjust 101.81 %).
4. **Touch copy targets are visually light:** "Copy" in `--fg-2`, no border, 44 px hit area, in rows and the header ssh line. They're sized before JS reveals them, so the reveal doesn't shift layout.

### Final review round (closing M2)
- **Phones:** the terminal block is one line ("ssh tty.directory" + copy button, "How to connect" on the right); telnet only on `/about/connect`. The sort links moved from a separate "Sort:" line into the Filters panel. Rows without a tagline no longer reserve an empty middle line. **At 375×667: list starts at y=224, 4 full rows visible** (the 4th ends at y=652); was y=401 and 2 rows. A browser check now enforces ≥ 4.
- `cargo test`: 104 tests. `browser_check.mjs`: 104 checks, all pass on the debug and release builds.

## M3 — Network guard (connect half) & liveness

**Acceptance:** the guard test suite passes; local fake servers are classified correctly; seeded apps go live with real status. **All met.**

### Verified
- `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `cargo test`: **132 tests** pass (96 unit, 36 integration).
- **SSH greeting follows RFC 4253 §4.2** (closing change): lines before the `SSH-` identification line are skipped (each ≤ 255 bytes, ≤ 8 KB total). A server that sends only non-SSH text, including text followed by silence (an SMTP `220` greeting), is `bad_banner` rather than a timeout. New tests cover pre-identification lines and endless chatter. Re-checked on the real network: SDF, ssh-chat and tilde.town are up (292–445 ms), as are all 7 telnet apps.
- **Fake servers on loopback** (`src/probe/liveness.rs` tests; loopback allowed only in `#[cfg(test)]`):

  | Server | Result |
  |---|---|
  | SSH good banner | up, and the server receives our identification line `SSH-2.0-ttydirectory_probe` |
  | SSH wrong protocol | `bad_banner` |
  | SSH line over 255 bytes, no newline | `bad_banner` |
  | SSH silent | `timeout` |
  | telnet that talks | up |
  | telnet silent but open | up |
  | telnet closes immediately | down |
  | closed port | `refused` |
  | TLS with a self-signed cert | up, `tls_note = untrusted` |
  | plaintext on a TLS port | `tls` |
  | TLS handshake that hangs | `timeout` |
  | production guard → 127.0.0.1, a non-resolving name, port 25 | blocked or dns, and never connects |
- **Scheduler end to end** (`scheduler::tests`): three verifying apps against fake servers. Talking telnet goes live. A closed port is rejected with "Couldn't connect to 127.0.0.1:N: the connection was refused." An SSH port speaking HTTP is rejected with "The server answered, but not with an SSH greeting." Transitions are unknown→degraded→down, then `daily_uptime` rows appear.
- **DB bookkeeping** (`tests/probe_db.rs`):
  - the status machine and transitions;
  - the 2-of-3 verdict, decided early;
  - a resubmission counts only its own round;
  - live → dormant after 14 days down, and back on the first ok;
  - the TLS note;
  - idempotent daily aggregation;
  - retention.
- **Browser** (`browser_check.mjs`, 111 checks, all pass on the release build after the Plex swap): `/api/status.json` served through DevTools with Aardwolf flipped to down updates the dot, label, title, players and header count in place, with no reordering or hiding. The next filter action uses the new status.
- **Real run (release build, real DNS and internet, 2026-11-22):** fresh DB → `import seed/sample.csv` → `serve` with `TTYD_PROBES=on`. **All 10 seed apps went live within 140 s** (2 of 2 checks each; the third isn't needed once two pass). All are up, with latency 138–788 ms. Discworld:4242, LambdaMOO:8888 and Level 29, the uncertain ones, all answer. `/healthz` reported `ok db; scheduler heartbeat 1s ago` throughout.

### What exists
- `migrations/0003_liveness.sql`: `status_transitions`, `apps.verify_started_at`, `app_status.tls_note`.
- `src/net_guard.rs`, connect half: `connect_tcp(&Validated, deadline)` (validated IPs only, IPv4 first, never re-resolves) and `connect_tls` (SNI = host; a recording verifier accepts certificates that fail validation for liveness and notes why, while handshake signatures are still verified). Plus `classify_io`.
- `src/probe/liveness.rs`: ssh / telnet / telnet+tls probes with §8-style messages.
- `src/domain/liveness.rs`: status machine, the verdict, cadence constants.
- `src/db/probe.rs`: `record` (check → status → transition → verifying/dormant transitions in one transaction), `aggregate_daily`, `retention`, `apply_dormant`, `targets`.
- `src/scheduler.rs`:
  - one loop with ±10 % jitter;
  - a semaphore for concurrency and one connection per host:port;
  - reloads the app list every 30 s;
  - spreads first checks over 60 s at startup;
  - aggregation 5 min after start, then hourly;
  - retention and dormancy daily;
  - a heartbeat for `/healthz`.
- Web: `/api/status.json` (display strings from the server; `players` only with MSSP data); a 30 s listing cache shared with `/`; `/healthz` reports the heartbeat age (503 after 120 s silent) or "probes off".
- `static/app.js`: refresh every 60 s and when the tab becomes visible again.
- Config: `TTYD_PROBES` (off in dev, on in prod, refused together with fake data).

### Changes found during the real run
- The first `daily_uptime` aggregation ran at startup, before any checks existed, so uptime stayed empty for an hour on a fresh start. It now runs 5 minutes after start, then hourly. Covered by the scheduler test.

## M4 — Telnet protocol & MSSP

**Acceptance:** real MUDs from the seed report player counts; parser tests pass; politeness limits are enforced (one connection per host:port, intervals). **All met.**

### Seed run that closed M4 (2026-11-22, release build, real network)
Fresh DB → `import seed/sample.csv` (16 apps) → `serve` with probes on. All 16 were live after 140 s. **7 MUDs report players, 539 total.** The header switched itself to "539+ people online right now across 16 live apps" (D27).

| App | Endpoint | Status | Players (MSSP) | Codebase | MSSP vars |
|---|---|---|---|---|---|
| Threshold RPG | telnet thresholdrpg.com:3333 | up | 120 | Custom | 43 |
| Realms of Despair | telnet realmsofdespair.com:4000 | up | 112 | SMAUG | 59 |
| Legends of the Jedi | telnet legendsofthejedi.com:5656 | up | 76 | LotJ 4.3 | 58 |
| Discworld | telnet discworld.starturtle.net:4242 | up | 73 | Discworld lib (current) | 29 |
| Materia Magica | telnet materiamagica.com:23 | up | 70 | Materia Magica 5.0.30 | 59 |
| Alter Aeon | telnet alteraeon.com:3000 | up | 50 | Alter Aeon v2.25 | 58 |
| Avatar MUD | telnet avatar.outland.org:3000 | up | 38 | – | 4 |
| SDF, ssh-chat, tilde.town | ssh | up | n/a (SSH) | | |
| Aardwolf, Achaea, BatMUD, LambdaMOO, Level 29, Vertrauen | telnet | up | no MSSP | | |

- **Seed changes:** 6 MUDs added after one `ttyd mssp` probe each (8 candidates; Lost Souls and 3Kingdoms didn't serve MSSP). Aardwolf stays on port 23, because port 4000 doesn't serve MSSP either.
- **Bug found and fixed while closing:** after the verification-time MSSP probe, an app that went live got an immediate *second* MSSP probe (an unneeded connection). It now waits a full meta interval. The test now keeps the scheduler running 1 s after go-live, so it catches this reliably instead of by timing.
- **New:** `ttyd mssp <host> <port> [--tls]` runs one MSSP probe (one connection, through `net_guard`) and prints the result. Used to vet seed candidates.
- **D27 headline rule:** "N+ people online right now" only with ≥ 3 reporting apps and ≥ 100 players; otherwise "{live} live apps · {up} up right now". Applies to the web header and `/api/status.json` (`headline`, `up_count`), and to the terminal welcome screen once it's built (M6). The page only switches form on reload, never in place.
- **`/about/crawler`** has a "Show live player counts" section: what MSSP is, that offering it makes counts appear, and a link to the spec. It's a shared snippet (`about::mssp_hint`) for the M8 owner edit page (noted in §21 M8).

### Earlier M4 findings
- Before the seed change, only Discworld reported. The probe was right in every case; the other servers don't provide MSSP to a non-logged-in client (details below).

### Verified
- `cargo fmt --check`, `clippy -D warnings`, `cargo test`: **159 tests** pass (120 unit, 39 integration). Browser check: 113/113 on the release build.
- **Telnet layer** (`probe/telnet_proto.rs`): data with `IAC IAC`; negotiation split byte-by-byte across reads; subnegotiation with escapes; unterminated subnegotiation; over-cap subnegotiation reported, not kept; malformed `IAC x` inside SB. The negotiator accepts only what it's told to, refuses each other option once, never acknowledges what's already true, and so can't loop.
- **MSSP parser** (`probe/mssp.rs`): multiple values, uppercased names, leading garbage, names without values, truncated payloads, invalid UTF-8, sanitization (ESC/bidi stripped, 200-char cap), at most 256 variables. PLAYERS outside 0–100,000 or non-numeric is ignored.
- **MSSP probe against fake MUDs:** reads MSSP after a login banner. Skips quietly when there's no offer or the SB is unterminated. On the wire it sends exactly `DONT MCCP2, WONT NAWS, DO MSSP`. A blocked target never connects.
- **Scheduler, politeness** (`scheduler::tests`): over 4.5 s against a MUD that counts connections, liveness every 500 ms and MSSP every 900 ms **never overlapped (max 1 connection)**, and the smallest gaps stayed within the ±10 % jitter. One MSSP probe runs during verification (exactly 1), so `app_meta` exists when the app goes live. `PLAYERS=999999` is not stored or sampled, and is logged as a warning with the slug.
- **Real run (release build, 2026-11-22), seed apps live, probes on for 100 s:**

  | App | MSSP |
  |---|---|
  | Discworld | ✅ 73 players, name, codebase "Discworld lib (current)", genre Fantasy, 29 variables; a `player_samples` row; header shows "73+ people online" |
  | Achaea | ❌ announces `WILL MSSP` but sends no data after `DO MSSP`, even with TTYPE answered (checked with a separate one-off script, one connection, 8 s). Probably only after login or on the plain-text `MSSP-REQUEST` (skipped in v1). |
  | Aardwolf | ❌ never offers MSSP on port 23 (offers MCCP/GMCP/ATCP instead), and sends nothing even when asked directly |
  | BatMUD | ❌ answers `WONT MSSP` |
  | LambdaMOO, Vertrauen, Level 29 | ❌ no offer (expected for a MOO and two BBSes) |

- `/about/crawler`: intervals from config, the SSH identification string, `probe.tty.directory`, what's stored, how to opt out, and the admin contact (or a neutral fallback in dev). The footer's Crawler link no longer 404s.
- Browser check: 113/113 on the release build.

### What exists
- `src/probe/telnet_proto.rs`: `Parser`, `Negotiator`, `cmd`, `escape`. Shared with the M6 telnet interface.
- `src/probe/mssp.rs`: `parse`, `Meta`, `probe` (4 s for the offer, then 3 s for the data).
- `src/db/probe.rs`: `record_meta` (app_meta upsert + player sample); `Target` gains `slug` and `probe_opt_out`.
- `src/scheduler.rs`: second job type (MSSP), shared one-connection-per-endpoint rule, verification-time MSSP, warning log for out-of-range PLAYERS.
- `src/web/pages/about.rs` + route `/about/crawler`.
- Config: `TTYD_ADMIN_CONTACT` (email or http(s) URL; required in prod).
- Process: `.editorconfig`, `rustfmt.toml` (`newline_style = "Unix"`), `tests/text_files.rs` (UTF-8, LF, final newline, no mojibake).

## M5 — Expanded rows, app pages, discovery

**Acceptance:** chart snapshots committed; the feed validates; deep links `/#slug` work; private connect produces the right commands, including the `uses_key_identity` case. **All met. Hand check passed 2026-11-23.**

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **179 tests** pass.
- **Chart snapshots** (insta, committed in `src/web/snapshots/`): `uptime_strip_mixed`, `uptime_strip_no_data`, `sparkline_day`, `sparkline_flat_zero`. Reviewed by eye before committing.
- **Feed:** submitted once to the W3C Feed Validator (release build, fake data, `TTYD_BASE_URL=https://tty.directory`, 33 entries). **Valid, 0 errors**, 2 warnings:
  - `SelfDoesntMatchLocation`: expected, because the feed was submitted as text rather than fetched from `https://tty.directory/feed.atom`.
  - `ContainsUndeclaredHTML` on the hostile fixture name `<script>alert(1)</script>evil` (correctly escaped). Fixed afterwards: entry `<title>` and `<summary>` now carry `type="text"`, and the feed test asserts it. Not resubmitted (you asked for one submission).
  - The feed test also parses the whole feed with quick-xml, checks that imported apps are excluded (D11) and that there are at most 50 entries.
- **Browser check: 140/140 on both debug and release** (`node scripts/browser_check.mjs`). The M5 additions cover:
  - expand by clicking a row, and collapse it again; the name link expands in place; several rows open at once; no players chart for SSH apps;
  - `Enter`, `o` and `Esc` (Esc collapses first); expansions follow their row through filter and sort changes;
  - the Start here jump;
  - **deep link `/#slug`** opens and scrolls to the row, also on `hashchange`;
  - **private connect:** off/on swaps the shown and copied command (clipboard read back), key-identity apps keep the plain command with the note, the setting persists across reloads;
  - `/a/<slug>`, no horizontal overflow at 375 on the app page and on an expanded row, and the no-JS behaviour (name links go to `/a/<slug>`).
- **Route tests** (`tests/app_pages.rs`):
  - Open Graph and canonical tags on every page, and `noindex` on the 404; `og.png` is served as a PNG;
  - the fragment; dormant, down, key-identity and TLS details;
  - `/a/<slug>` shows public states only on a real DB, including the D20 ban;
  - `/random` (302 to an up app, `no-store`);
  - Start here, New this week and the private-form attributes;
  - the `/about/*` pages;
  - `ttyd feature` sets the rank and writes `audit_log`.
- **Private connect commands** (`domain::connect` unit tests): SSH gives `ssh -o PubkeyAuthentication=no -o ForwardAgent=no [user@]host [-p N]`; telnet and telnet+tls have no private form; SSH apps with `uses_key_identity` have no private form and show the key-identity note instead.

### What exists
- **Routes:** `/a/{slug}`, `/a/{slug}/fragment`, `/random`, `/feed.atom`, `/about`, `/about/connect`, `/about/private-connect`, `/about/crawler`.
- **`src/web/chart.rs`:** server-rendered SVG. The 30-day uptime strip has a `<title>` per bar plus a hidden table for screen readers; the 24 h player sparkline needs at least 2 samples. No chart library.
- **`src/web/pages/app.rs`:** the status line (D28 relative times), the expanded block (description, charts, details list), and the app page. External links use `rel="nofollow ugc noopener"`; MSSP `WEBSITE` is shown only if it's a valid http(s) URL.
- **`src/web/pages/feed.rs`:** Atom, the 50 most recent non-imported live apps.
- **`src/web/pages/layout.rs`:** Open Graph and Twitter tags on every page, canonical URL (or `noindex`), Atom alternate link.
- **`src/web/pages/directory.rs`:** Start here (up to 8 featured live apps, by rank), New this week (non-imported, live within 7 days, at most 6), the private-connect toggle, and `data-private` on SSH commands.
- **`src/db/detail.rs`:** the detail query (status times, 30 days of uptime, 24 h samples, MSSP meta).
- **CLI:** `ttyd feature <slug> <1–99|none>` writes `audit_log` (`feature`/`unfeature`, `via=cli`) and warns if the app isn't live.
- **`static/app.js`:** inline expand via the fragment (refreshed if older than 60 s), deep links, keyboard, private connect (`localStorage`, wrapped in try/catch).
- **`static/og.png`** (26 KB), generated by `scripts/make_og_image.mjs` (headless Edge, Plex inlined).

### Try it
```sh
TTYD_DEV_FAKE_DATA=1 cargo run -- serve
# then open http://localhost:8080/#pixelwar, /a/aardwolf, /random, /feed.atom
cargo run -- feature aardwolf 1      # needs a real DB; `none` removes it
```

Screenshots (release build) are in `screenshots/m5/`: `1280-expanded`, `375-expanded`, `1280-app-page`, `375-app-page-dormant`, `1280-private-connect`, `1280-light`, `1280-dark`, `375-light`.

## M6 — Terminal interfaces

**Acceptance:**
- `telnet localhost 2323` and `ssh -p 2222 localhost` both show the directory, navigate, search and quit cleanly;
- golden tests pass;
- escape-injection tests pass;
- the welcome screen shows the right-now sections with real data, omits empty sections, and `r` works repeatedly;
- first byte measured (≤ 50 ms locally).

**Met in automated tests and a real-data run. Your hand check with real clients is still to do** (below).

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **218 tests pass** (152 unit, 66 integration), built in the normal `target\` (no extra target dirs).
- **Final real-data capture (after your fixes):** run from `bin\ttyd-dev.exe` on side ports with probes on, against the seed-DB copy with notes set on three picks. Start here shows the notes; LambdaMOO and tilde.town (no note, no MSSP genre) have an empty column in the terminal and "mud" / "pubnix" on the web. `--note` with 44 characters is refused: "at most 32 are allowed".
- **Golden files** (insta, `tests/snapshots/`, 14 files, reviewed by eye):
  - welcome at 60×24, 80×24, 120×40, 80×16 (trimmed), and with nothing up;
  - list pages at 80 and 60 columns;
  - help;
  - details for a MUD with players, an SSH app, telnet+tls, down, dormant and key identity.

  The review caught two bugs, both fixed: the uptime line was 62 characters at 60 columns, and long `Web` links broke mid-word.
- **Width invariant:** every view at widths 60–120 and heights 12, 24 and 60. Every line is at most width − 1, except connect commands and links. The welcome screen at 80×24 is at most 24 lines including the prompt.
- **Escape injection:**
  - hostile names, taglines, tags, descriptions, notes, URLs and MSSP fields: SGR, OSC title, cursor moves, C1 CSI, BEL, BS, CR, bidi, zero-width, NUL, DEL, tab, emoji;
  - a 64-case property test over arbitrary Unicode;
  - the session's output bytes are only 0x20–0x7E plus CRLF.
- **Telnet over loopback:**
  - negotiation is exactly `WILL ECHO, WILL SGA, DO NAWS`, and the client's answers get no reply;
  - NAWS 100 columns turns on taglines;
  - echo; `h`, `r` twice (two different apps), a number after a details view;
  - `l`, `n`, `p` with the right prompts; `s`, `k`, `new`;
  - unknown command, out-of-range number;
  - arrow keys and backspace are swallowed;
  - `q` closes;
  - `WONT NAWS` renders at 80 columns without waiting;
  - the 3rd connection from one IP is refused with a message (per-IP limit set to 2 in the test).
- **SSH over loopback** (russh client):
  - `none` and password auth accepted;
  - PTY 120 columns shows taglines;
  - echo with a PTY, none without (`ssh -T` style);
  - `window-change` to 60 narrows the next view;
  - `q` sends exit status 0 and closes;
  - refused: `exec`, `subsystem`, agent forwarding, X11, a second session channel, direct-tcpip and `tcpip-forward`, with the session still usable afterwards;
  - over the per-IP limit, auth is refused;
  - the host key is created once and reloaded with the same fingerprint, and is 0600 on Unix.
- **First byte of the welcome screen** (local, debug build):
  - telnet: p50 1.0 ms, max 10.1 ms; whole welcome p50 1.3 ms (n=30);
  - SSH, from the shell request: p50 0.6 ms, max 1.2 ms; whole welcome p50 0.7 ms (n=20);
  - the test fails if the median goes over 50 ms.
- **Real-data run (2026-11-23):**
  - a copy of the M4 seed DB, probes on, served on side ports;
  - captured with a scripted telnet client at 80×24;
  - Busiest now showed 5 MUDs with live MSSP counts (482 people online);
  - Start here was set with `ttyd feature` in the copy;
  - Back up and New this week were correctly omitted (no transitions; all apps imported).

### What exists
- `src/term/render.rs`: welcome, list, details, help, messages. Pure; all text through `sanitize::for_terminal`.
- `src/term/snapshot.rs`: snapshot rebuilt every 30 s; welcome pre-rendered at 60/80/120 × 24; no DB query on the connect path.
- `src/term/session.rs`: line editor (server echo, BS/DEL, CR LF / CR NUL, Ctrl-C/D/U, escape sequences swallowed, 256-byte cap), command loop, `drive()` shared by both transports, idle 10 min, session 2 h.
- `src/term/telnet.rs`, `src/term/ssh.rs`: transports. `src/term/limits.rs`: 10 per IP, 500 total, shared.
- `src/domain/rightnow.rs` (Busiest now, Back up, sections, dedupe, up-or-degraded filter); `src/db/rightnow.rs` (Back up from `status_transitions`); `src/domain/labels.rs` (labels shared with the web).
- `ListingRow.status_since`; the fixture has Back up events and a consistent dormant app.
- `telnet_proto::Negotiator`: `offer_local` / `request_remote` (RFC 1143-style pending state, so answers to our own offers aren't acknowledged).
- `ttyd serve` starts telnet and SSH; the host-key fingerprint is logged at startup.

### Fixes before closing (your list, 2026-11-23)
1. **Access labels** reworded in `domain/labels.rs`, shared by the web and the terminal.
2. **Start here notes (D31):**
   - `ttyd feature <slug> <rank|none> [--note "..."]`;
   - the note is sanitized with `clean_line`, at most 32 characters (CLI error and DB CHECK), and audit-logged;
   - without `--note` the note is kept; `--note ""` clears it; `none` clears rank and note;
   - shown on the web (Start here `.pk`, still hidden on phones) and on the terminal welcome screen;
   - falls back to the MSSP genre (`app_meta.genre`, now on `ListingRow`), then the kind.
3. **Terminal details:** separate Kind and Protocol lines; the status line uses `, `.
4. **`scripts/dev-bin.ps1`** (fixed: no global `ErrorActionPreference = 'Stop'`, which made PowerShell 5.1 treat cargo's stderr progress as fatal) builds and copies to `bin\ttyd-dev.exe` (`/bin` is gitignored). `README.md` (local development only until M9) says to run the local server from there, so `target\` is never locked. *(Replaced on 2026-12-06 by `cargo dev-install`; see M7.)*

### Build size (your request)
- `Cargo.toml`: `[profile.dev] debug = "line-tables-only"`, `[profile.dev.package."*"] debug = false` (the test profile inherits these); `autotests = false` plus one `[[test]] main` (`tests/main.rs`, each file a module). Test names are now `<file>::<test>`.
- **Before:**
  - `target/` 19.13 GB: `debug` 13.10, `alt` 5.25, `release` 0.78;
  - one integration-test binary was about 16 MB exe + 140–160 MB PDB, times 10 binaries.
- **After:**
  - `target\alt` deleted;
  - a complete fresh build with all tests in `target\m6` is 2.23 GB, against 5.25 GB for `target\alt` with the old settings (which didn't even include the new tests);
  - the single test binary is 18 MB exe + 26 MB PDB;
  - `target/` total is 17.55 GB.
- **Why total `target/` only dropped 1.6 GB:**
  - `target\debug` grew from 13.10 to 14.55 GB, because my first `cargo test` there compiled dependencies under the new profile before failing on your locked `ttyd.exe`;
  - its older artifacts are still there.
- **Cleanup at the end of M6:**
  - `target\alt` and `target\m6` deleted; no extra target dirs remain;
  - `target\debug` is 15.19 GB, mostly stale artifacts from the old debug-info settings;
  - `cargo clean` (safe now that the server runs from `bin\`) would bring `target/` down to roughly the 2–3 GB of one fresh build;
  - C: had 2.5 GB free afterwards.

## M6.5 — Single-user apps in scope (D32)

**Acceptance:** golden files and screenshots updated; the browser check passes; no "multi-user" claims left in user-facing copy except where it describes the `multi_user` flag. **Met.** The hand check is still to do, together with M6's.

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **224 tests pass** (153 unit, 71 integration).
- **Browser check: 146/146 on both debug and release** (6 new):
  - single-user apps are listed by default;
  - Multi-user only hides them, is counted in "Filters · N", and is reflected in the URL (`?multi=1`);
  - turning it off shows them again;
  - without JS, `?multi=1` filters server-side and the box is checked.

  Screenshots (release) are in `screenshots/m6.5/`, including `1280-filters-multi-user.png`.
- **Copy test** (`tests/scope.rs`):
  - renders every page (`/`, `/?multi=1`, all `/about/*`, every app page and fragment, the feed, status JSON, the 404) and every terminal view;
  - fails on "multi-user", "multiuser" or "shared live with other users" outside an allowlist of phrases that describe the flag: "Multi-user only", `[m]ulti-user`, the `Users` line, and /about's "whether it's multi-user";
  - also checks the new tagline in the header, `<title>`, `og:image:alt`, the feed subtitle and /about.
- **Client/server parity:** 5 new queries (`multi=1`, with kind, with a search that only matches the single-user app, `multi=0`, `multi=yes`). The guard against vacuous passes now lists two deliberately empty queries instead of one, the second being the new `multi=1&q=haiku`.
- **Import:**
  - empty means yes for mud/bbs/pubnix;
  - an explicit `no` wins over the default;
  - ssh-app/other with an empty value is invalid, naming `multi_user`;
  - a bad value is invalid;
  - the old 9-column header is refused, naming `multi_user`;
  - rows inserted without the column are multi-user, and the CHECK refuses other values.
- **Terminal:**
  - welcome title `tty.directory - every live app you can ssh or telnet into` (57 characters; fits 60);
  - `[m]ulti-user` in help;
  - `Users` line in details (golden files regenerated and reviewed);
  - over telnet: `s haiku` finds 1, `m` on gives "0 apps (multi-user only)", `l` titles carry "(multi-user only)", `m` off finds it again.
- **towel.blinkenlights.nl:**
  - imported into a scratch DB and verified by the real probes (live after ~120 s, status up, Users: Single-user);
  - added to `seed/sample.csv` as kind `other`, `multi_user` no, tags art;retro, name "Blinkenlights ASCII Star Wars".
- **Open Graph image** regenerated (`static/og.png`, the tagline on one line at 44 px).

### What exists
- Migration `0005_multi_user.sql` (`NOT NULL DEFAULT 1 CHECK (multi_user IN (0, 1))`).
- `domain::validate`: `multi_user` field and `default_multi_user(kind)`.
- `import`: the 10th column. `ListingRow.multi_user`, `App.multi_user`. `Query.multi`.
- Web: Filters checkbox, `data-m` on rows, `app.js` parse/match/serialize, the `Users` line on the expanded row and app page.
- Terminal: `m`, titles, help, the `Users` line. `domain::labels::users_label`.
- Copy: header, `<title>`, meta description, `og:image:alt`, feed subtitle, /about (new inclusion rules), /about/crawler, README, CLI `--help`, CLAUDE.md, OG image.

## M7 — Accounts, likes, submissions

**Acceptance:** the full submit → verifying → live flow works end to end; rejection reasons are readable; limits trigger correctly; CSRF and auth tests pass. **Met.** Your hand check with the real GitHub app passed (2026-12-06).

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **254 tests pass** (183 unit, 71 integration; the extra one is the `.env` parser test).
- **End to end** (`src/web/flow_tests.rs`, 14 tests; the real router and scheduler, a fake GitHub, fake servers on loopback):
  - **Submit → live:** form → `/submissions/<id>` → live after 2 of 3 checks. Then public, with "Submitted by @octo" and the Users line, and in the feed and `/me`.
  - **Rejected → resubmitted:** a closed port is rejected with "Couldn't connect to 127.0.0.1:N: the connection was refused." and "Check 1 failed: the connection was refused". Editing the port and saving sends it back through verification, and it goes live.
  - **Validation:** field errors shown next to the fields with values kept; a private address (named or literal) is refused in plain words, as is an unknown name; a duplicate endpoint gets "already being verified" with a link.
  - **Login and sessions:**
    - the session cookie holds a token while the DB holds only its SHA-256;
    - admin comes only from `TTYD_ADMIN_GITHUB_IDS`;
    - no avatar is stored or shown;
    - logout needs CSRF and kills the session;
    - login rotates the session;
    - a missing or mismatched `state`, a refused code, and open-redirect attempts (`//evil`, `https://evil`) are all handled;
    - without a GitHub app configured, `/login` says so (503).
  - **CSRF:** a missing, wrong or another user's token, and a foreign `Origin`, are all refused (403), and nothing is created.
  - **Limits:**
    - per user: "You've submitted 2 apps in the last 24 hours … again in 24 hours" and "You have 1 app being verified";
    - per IP: 429 with "Try again in 1 hour" plus `Retry-After`, and the login bucket.
  - **Likes:**
    - logged out: 401 and a "Log in to like" link;
    - toggle works with JSON and without JS (redirect back, on-site only);
    - bad token and unknown app are refused;
    - a 1-day-old GitHub account gets "accounts need to be at least 30 days old";
    - banned users can log in but not like or submit.
  - **Edit rules:**
    - a tagline change keeps an app live; a port change starts a new round and wakes the scheduler;
    - other users can't edit, admins can;
    - once there's a verified owner, the submitter can't.
  - **Account deletion:** needs the confirm box; deletes the user, likes and sessions; the submission stays with no name; owned apps are released; one audit row (`login=octo released_apps=1`).
- **HTTPS client** (`net_guard` unit tests): a request through the guard to a TLS server signed by a test CA; POST body; **untrusted certificates refused (strict validation; no request sent)**; 1 MiB body cap; `https://` only; loopback and mixed-address hosts refused before connecting.
- **Unit tests also cover:**
  - the CSRF rules, return-path safety, cookies, token hashing, constant-time compare;
  - GitHub `/user` parsing (sanitized login, hostile values refused), RFC 3339 parsing;
  - rate-limit buckets (refill, salt rotation at midnight, D19 client IP);
  - `featured_note` and `multi_user` validation.
- **Lint:** `hyper::client`, `http1::handshake` and `reqwest` are banned outside `net_guard.rs`, with no exceptions (the GitHub client goes through `fetch_https`).
- **Browser check: 167/167 on both debug and release** (21 new):
  - logged out: "Log in" returns to the current page, and `/submit` asks you to log in;
  - no images anywhere;
  - with a `dev-login` session against a seed-DB copy:
    - `/submit` at 1280/768/375 in light and dark without overflow;
    - the header shows `@login` and Log out;
    - form helpers: port per protocol, key-identity box for ssh only, multi-user preset for mud;
    - Like toggles in place and back, on the app page and in an expanded row (the row's Likes cell follows and keeps its screen-reader text);
    - `/me` at 1280 and 375.
- **Found and fixed by the browser check:**
  - at 375, the logged-in header ran 21 px past the edge; Log out now lives on `/me` on phones, and long logins are cut;
  - the JS like count overwrote the row cell's screen-reader " likes" text.

  Screenshots (release) are in `screenshots/m7/`.

### What exists
- `net_guard`: `Guard::fetch_https` (hyper HTTP/1.1, strict TLS, pinned IP, SNI, size cap, 10 s), `DynResolver`.
- `web/github.rs` (GitHub trait, `GitHubHttp`, `/user` parsing); `web/auth.rs` (sessions, `Viewer`/`ClientIp` extractors, CSRF, login/callback/logout); `web/rate_limit.rs`; `web/account.rs` (submit, status + JSON, edit, like, `/me`, delete); `web/pages/account.rs`.
- `submit.rs`: the §8 pipeline and edit rules, `may_act`, `may_edit`.
- `db/users.rs`: users, sessions, likes, submissions, account deletion. `db/apps.rs`: `update_fields`, `verification_checks`, `submitter_login`.
- Migration `0006_sessions.sql`. `ValidApp.uses_key_identity`.
- The scheduler's `reload_now` flag (new submissions are checked within a second).
- `ttyd dev-login <name>` (dev only, refused in prod): a local test user and a session cookie.
- `app.js`: Like without a page load, a 5 s status poll, form helpers. CSS: buttons, forms, Like, status.
- Config: `TTYD_LIMIT_*`. CSP `img-src 'self'`.
- **Dev tooling, no PowerShell (your request):**
  - `cargo dev-install` (a cargo alias in `.cargo/config.toml` for `cargo install --path . --debug --root .dev`) replaces `scripts/dev-bin.ps1`; the local server runs from `.dev/bin/ttyd`;
  - `ttyd` reads `./.env` (gitignored; template `.env.example`, no secrets): variables set in the shell win, and the file is ignored when the real environment says `TTYD_ENV=prod`;
  - hand-written parser (`KEY=value`, comments, optional quotes and `export`), no new crate; parse errors name the line, never the value.

## M8 — Claims & admin

**Acceptance:** every method is verified against local fake servers or a mocked resolver; transfer protection tests pass; admin actions are logged. **Met.** Your hand check (2026-12-06) confirmed the admin actions and a real failed claim against the Discworld listing; the claim methods are still verified against fakes only (see Known gaps).

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **292 tests pass** (221 unit, 71 integration; 38 new).
- **Every method passes with the right token and fails with a near-miss and with another user's / another app's token** (`src/claims/tests.rs`):
  - `dns`: mocked TXT resolver. Other TXT records alongside are fine; a record at the host itself (not `_tty-directory.<host>`) doesn't count.
  - `https`: a TLS server on loopback with a certificate from a test CA. Same-host redirects followed (2 hops); a third hop, another host and plain HTTP refused; over 16 KB refused; HTTP 404 reported; an untrusted certificate refused before any request.
  - `mssp`: fake MUD. Bare token and full line both match (your point 5); a missing variable and a token in the login banner (in-band text) don't.
  - `ssh-ident`: fake server. A token on a line *before* the identification line doesn't count.
  - `ssh-banner`: a real russh server with an Ed25519 key. It counts what the client tries: **exactly one `none` attempt, zero credential-carrying attempts.**
  - Matching rules (exact line, CRLF/BOM/whitespace tolerant, constant-time); methods per endpoint (IP literals get no `dns`/`https`); §9.2 order wins when several match.
  - One connection per endpoint: a check waits for a held endpoint, gives up in plain words, and releases it afterwards.
- **Ownership rules** (`src/claims/ownership_tests.rs`, real SQLite):
  - wrong-user, near-miss and wrong-app tokens fail; expired claims return "no claim" and a new token is issued;
  - the owner's token still works 400 days later (point 2);
  - transfer refused while the owner's proof is published;
  - 72-hour pending; pressing Verify again keeps the deadline; nothing settles before the deadline; then it completes;
  - cancelled when the owner publishes again, or the claimant's proof is gone (point 3), or the owner re-verifies;
  - admin block (the claim is spent) and allow now;
  - release, then an immediate claim by someone else;
  - **endpoint change keeps ownership with the proof on the new address, and releases it (`release_endpoint_change`) without it** (point 6); the released owner can no longer edit;
  - an MSSP claim end to end on an IP-literal telnet app.
- **Routes** (`src/web/flow_tests.rs`, 7 new):
  - `/admin` and every admin POST: 404 for logged-out users and non-admins; foreign `Origin` or bad token refused (403);
  - every admin action writes exactly one audit row: hide (reason sanitized, bidi stripped), unhide, feature (bad rank refused, no row), ban, unban, delete (slug survives in `detail`); no-op actions answer 409 and write nothing; admins can't be banned;
  - banning hides the user's submission and voids their like; unbanning restores the listing exactly;
  - owner controls: settings and the ownership warning on the edit page; the MSSP hint only for a telnet app without MSSP data that hasn't opted out (and never for ssh); owner-set dormant survives a successful check while a self-dormant app still revives; release; delete needs the confirm box; others get 403;
  - claiming over the web: login prompt; the claim link on the app page; methods for an IP-literal SSH app; the same token on reload; "not verified" with per-method notes; CSRF; verified → "Verified owner @login" and "Your listings" on `/me`; **the 11th verify attempt in an hour is a 429**;
  - verifying and rejected apps can't be claimed; hidden ones only by an admin, owner or submitter.
- **Lint:** russh's `client::connect(` (it dials by itself) is now banned outside `net_guard.rs` too.
- **Browser check: 186/186** (debug build; fake-data server for the public pages plus a DB-backed server with an admin `dev-login` session on a copy of `data/m4-seed.sqlite`). New: the claim page, owner edit page and `/admin` at 1280/768/375 in light and dark without overflow; the token line format; owner settings shown to an admin.
- **Found by the screenshots:** at 375, hostnames in the instructions broke mid-word (`break-all`); now they only break when they must.
- **Found in your hand check:** the check results ran the method name into the status ("DNS TXT recordnot found"). They're now a two-column list (method | "Not found." plus the note) that stacks on phones; checked at 1280 light and 375 dark against the real Discworld listing.

### What exists
- `src/claims/`:
  - `mod.rs`: tokens (32 chars from the CSPRNG), matching, `Checker` (all applicable methods concurrently, report in §9.2 order, plain-language notes, never remote text);
  - `https.rs`: 5 s, 16 KB, same-host HTTPS redirects ≤ 2, port 443;
  - `ssh.rs`: reads the identification line itself, then hands the guarded stream (with the bytes already read replayed) to the russh client for `none` auth and the banner;
  - `ownership.rs`: verify, transfer protection, `settle_due`, admin block/allow, release, `follow_endpoint`/`apply_follow`.
- `net_guard`: `Guard::txt` (TXT through the guard's resolver, hostname rules applied, 5 s); `fetch_https_limited` with `FetchLimits`; `HttpsResponse.location`; test-only `with_test_roots`; IPv6 literals in HTTPS URLs.
- `scheduler::Endpoints`: the one-connection-per-endpoint set, shared by the scheduler and claim checks.
- DB: `db/claims.rs`, `db/audit.rs` (every audit write; the two older inserts now use it), `db/admin.rs`; `apps::set_owner_dormant`, `set_probe_opt_out`, `has_meta`. Migration `0007_claims.sql`.
- Web:
  - `/a/<slug>/claim` (GET/POST);
  - `/a/<slug>/owner` (owner controls);
  - `/admin`, `/admin/a/<slug>`, `/admin/a/<slug>/{hide,unhide,feature,delete}`, `/admin/transfers/<id>/{block,allow}`, `/admin/users/<id>/{ban,unban}`;
  - `/me`: your listings, your claims, pending transfers away from you (as a notice);
  - the app page: "Verified owner @login" and "Claim this listing";
  - the edit page: the ownership warning, owner settings, the MSSP hint;
  - `/about/crawler` points to the claim link.
- `serve` runs a 60 s task that settles due transfers (independent of `TTYD_PROBES`).

## M9.7 — Findability extension (D40) and newcomer guides (D41)

**Acceptance:** category pages have their own H1, title and canonical and show only their kind; client and server agree on every URL; the first sentence is right for every status and kind, with players only when fresh; `/stats` follows D11 and D27; "Try one now" lists only live, up apps; IndexNow sends nothing on its first run and retries failures; Lighthouse and the browser check pass on the new pages. **Met. Closed 2026-12-07** after your hand checks (the first one found the small-phone layout bug; the second, at 340 px, passed). The point-2 deviation (terminal line one line at 375) was accepted; `./data/ttyd.sqlite` stays the dev default (your decision).

### Verified
- fmt and clippy clean; **348 tests pass** (249 unit, 99 integration; 23 new).
- **Category pages** (`tests/categories.rs`):
  - each page has its own `<title>`, H1, canonical URL and `CollectionPage` JSON-LD;
  - only its kind's rows are visible, its tab is a real link marked current, and New this week is hidden;
  - `/` keeps its lede, and the tabs link to `/muds` and the other category pages;
  - `/other` is a 404.
- **Redirect:**
  - `/?kind=mud|bbs|app|ssh-app|pubnix` is a 301 to its page, and `/?kind=other` renders;
  - `/?kind=mud&sort=uptime` renders with canonical `/muds`;
  - `/?kind=mud&q=…` and `/muds?q=…` show the same rows.
- **JS parity, extended:**
  - for all 30 queries, the client computes the same tab and sort-link hrefs as the server;
  - the URL it would push equals the server's active-tab link;
  - `paramsFor(hrefFor(p)) == p` (round trip);
  - the harness follows redirects like a browser, and exactly the three bare-kind queries redirect.
- **First sentence** (unit tests on fixture details):
  - up with players; degraded ("up, though its last check failed"); down; dormant ("down for over 14 days"); unchecked ("It hasn't been checked yet.", no time);
  - stale players are never mentioned;
  - TLS gives "over TLS at host:port with a MUD client";
  - all five kind phrases;
  - the `<time datetime>` element appears, and is absent when unchecked.
- **Description precedence:** human description (whitespace collapsed, cut at a word with "…" when over 160 characters) > tagline > generated sentence. The page tests confirm the meta description and JSON-LD carry the same text.
- **`/stats`:**
  - "Submitted in the last 30 days" leaves out imported rows and older ones, with the 30-day edge included;
  - per-kind live and up counts are correct;
  - the headline follows D27;
  - the page shows the same 43 live as `/`.
- **Guides:**
  - all four guides and the index render with canonical URLs, Article JSON-LD and the CC BY 4.0 note; unknown slugs are 404s;
  - the SSH guide links to Private connect;
  - "Try one now" never lists down, degraded, unchecked, dormant or other-kind apps, puts Start here picks first, and the SSH guide lists ssh only (capped at 4);
  - with nothing up, it shows "None of them is up at this moment." and links to the category page.
- **IndexNow** (`src/indexnow.rs`, against a local fake HTTPS server through `net_guard`):
  - the first run sends nothing;
  - a change sends one POST to `/indexnow` with `host`, `key`, `keyLocation` and the sorted `urlList` (new and changed URLs), and nothing when nothing changed;
  - 503, 429 and network failures keep the old state (retried next run);
  - 403 is not retried;
  - enabled only with prod, an https base URL that isn't localhost or loopback, and a key;
  - the key format is enforced.
- **Key file:** `/<key>.txt` serves the key as text/plain when configured; other names and unconfigured servers get a 404.
- **Sitemap and llms.txt** list the four category pages, `/stats`, `/guides` and the four guides; nothing for `/other`.
- **Browser check 235/235.** The new checks:
  - `/muds`, `/bbs`, `/apps`, `/pubnix`, `/stats`, `/guides`, two guides and an app page at 1280 light and dark, 768 and 375 light and dark: no horizontal overflow, no console or CSP errors;
  - **≥ 4 list rows above the fold at 375×667 on every category page**;
  - in-place switching: clicking MUD changes the URL to `/muds`, the title, H1, rows, Start here, search placeholder and New this week, with no page load;
  - sorting keeps the path, and the BBS tab gives `/bbs?sort=uptime`;
  - **Back** restores MUDs with its sort, then the home page (lede, picks, New this week); Forward works;
  - phones show at most 4 picks, recomputed per kind;
  - Copy and Private connect work on app pages and guides (see "Found and fixed").
- **Lighthouse 12** (headless Edge, release build, `data/m4-seed.sqlite` copy):

  | Page | Mobile perf / a11y / BP / SEO | Desktop | CLS |
  |---|---|---|---|
  | `/muds` | 99 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/bbs` | 99 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/guides` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/guides/first-mud` | 99 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/guides/ssh-apps` | 99 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/stats` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/a/aardwolf` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |
  | `/` | 99 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 |

  The mobile 99s are Total Blocking Time of 60–130 ms under simulated throttling, varying between runs. `/privacy`, which this milestone didn't touch and which runs almost no script, also measures 99 now (100 at M9). So it's this machine's load, not the change; LCP is 1.66 s mobile and 0.37 s desktop as before.

### Found and fixed
- **Copy and Private connect never ran off the directory.** In `app.js` they sat after the `if (!form || !list) return;` guard, so app pages (and now the guides) showed plain text with no Copy, and the Private connect setting wasn't applied there. This predates M9.7. Both now run on every page; the toggle itself stays on the directory. When `#announce` is missing (it's only on the directory), app.js creates it.
- **Category pages on phones showed 3 rows above the fold** (§12.4 wants 4), caught by the browser check. On phones (< 720 px) the intro sentence and the count line are hidden (the search box already gives the count). The H1 and the guide link stay, and desktop and tablet are unchanged.
- **"Try one now" touch targets:** names and commands were 20 px tall (Lighthouse a11y 96). They're now 24 px.
- **Tests that pinned the old URL contract, updated with the reason:**
  - `link_helpers` (category kinds now go in the path);
  - the M9.6 flow test (`/?kind=ssh-app` alone now redirects; it still filters with another parameter, and `/apps` shows the app);
  - `server_side_filters_and_sorts` (uses `/bbs`);
  - `one_live_count_tabs_and_sort_headers` (hrefs `/bbs?dormant=1…`; on a category the search placeholder counts that kind, and the home count is in `data-search`).

### What exists
- `src/web/pages/category.rs`: the four categories (H1, title, description, intro, guide link), heading blocks and count lines.
- `directory.rs`: renders every heading (one shown) and filters Start here per kind with `data-extra` past the 4th. It also hides New this week on categories and sets the category head (title, description, canonical, JSON-LD).
- `domain::listing`: `category_path` and `CATEGORY_PATHS`; `Query::href()` puts the kind in the path, and `Query::is_bare_category()` exists.
- `web/mod.rs`: the four category routes, the 301 from `/`, `/stats`, `/guides`, `/guides/{slug}`, and `/<key>.txt` when configured.
- `app.rs`: `kind_phrase`, the generated sentence (`p.first`, always shown under the tagline), and `description()` with the precedence. `findability::app_ld` takes the description.
- `stats.rs`, `guides.rs` (the approved texts, `try_now`, Article JSON-LD).
- `findability`: `category_ld`, `sitemap_entries` (shared by the sitemap and IndexNow), and the llms.txt lines.
- `src/indexnow.rs`, `config::valid_indexnow_key`, and the spawn in `serve`.
- `app.js`:
  - pure `hrefFor`, `kindFromPath` and `paramsFor` (exported for the parity test);
  - the kind→path map read from the tab links;
  - pushState for tabs, replaceState for everything else;
  - popstate restores the controls;
  - `syncCategory` shows the heading, title, placeholder, Start here and New this week for the kind.
- CSS: category headings, `p.first`, "Try one now", the phone rules.
- `/about` links to the guides and `/stats`.
- README "6. Search engines" (IndexNow key, Search Console, Bing) and the config row; `deploy/ttyd.env.example` has an empty `TTYD_INDEXNOW_KEY=`.
- No new crates.

### Assumptions
- IndexNow keeps its last state in memory: after a restart the first run records only. Changes made while the server was down reach search engines through the sitemap.
- IndexNow submits sitemap URLs whose `lastmod` (`updated_at`) changed, plus new and removed ones. Status changes don't count (they'd ping every few minutes). Static pages are only sent when they first appear.
- A rejected ping (4xx other than 429) isn't retried for those URLs; the next change sends them again.
- The category heading's count line and the hidden headings don't update with the 60 s status refresh; they update on the next load. The home lede's numbers still refresh in place.
- `/?kind=other` stays a filtered home page with the home canonical (`other` has no page, as agreed).
- `/stats` counts "submitted" by `live_at` within 30 days, imports excluded, like New this week.

## Release builds via GitHub Actions (D43, your request, 2026-12-13)

### What exists
- `.github/workflows/ci.yml`: fmt, clippy, tests (cached dependencies) and the `update.sh` tests, on every branch push and PR.
- `.github/workflows/release.yml`: on a tag `v*`, CI, then native builds on `ubuntu-22.04-arm` and `ubuntu-22.04`, the test suite on ARM64, `deploy/smoke.sh` (starts the binary: SQLite, ring, web, ssh, telnet), `deploy/package.sh` (tarball, checksum, glibc ≤ 2.35), and a GitHub Release.
- `deploy/update.sh <version>` and `deploy/tests/update_test.sh`.
- `build.rs`: `ttyd --version` prints e.g. `ttyd 0.1.0 (43a09d6)`. Docker takes the commit as a build argument.
- `.gitattributes`: LF everywhere (shell scripts, and the exact bytes sqlx checksums in migrations).
- README: install and upgrade through releases, the token, "Releasing", and building from source as the alternative.
- No new crates.

### Decisions and findings
- **Native ARM runners apply.** The repository is public, where they are free; since January 2026 they also work in private ones (counted against the plan's minutes). No cross-compiling.
- **GitHub retires both `ubuntu-22.04` images on 2027-04-17**, with planned failures from 2027-03-23. How to switch is at the top of `release.yml`.
- **Rollback also restores the database after a migration** (beyond the request): sqlx refuses a database with migrations the binary doesn't know, so the old binary alone wouldn't start. The migrated file is kept aside.
- **Rollback restores the unit files too**, and runs on Ctrl-C or a lost SSH connection.
- **The suite had never run on Linux; two tests failed there**, always, because Linux refuses a closed port at once while Windows takes ~2 s. Both relied on that delay and now wait for the condition they need; no assertion was loosened:
  - `verifying_apps_go_live_or_get_rejected` stopped before the daily aggregation it checks;
  - `closed_port_is_rejected_with_a_readable_reason` resubmitted within the same second as the old failures (rounds are tracked in whole seconds; real checks are minutes apart).

### Verified
- Windows and Linux (Debian 12 container): fmt, clippy, **378 tests** (256 unit, 122 integration).
- `update_test.sh`: 15 scenarios, among them checksum mismatch, unhealthy release, rollback after a migration, interruption, wrong architecture, private repository and token handling. Sabotaging the script (no checksum comparison, no rollback, no database restore, unit files not restored, token in the arguments) fails the matching tests each time.
- **End to end with real binaries**, built on Ubuntu 22.04, on Ubuntu 24.04 with real systemd and the real unit (no network, a local stand-in for GitHub's API): first install; a release that migrates and then fails `/healthz` (rolled back in 35 s, data intact); a tampered download; a good upgrade with a migration (3 s).
  - It found a bug the stubbed tests had missed: without a `backups/` directory (every new server), the script stopped silently before updating. Fixed, with a test, and unexpected errors are now always reported.
- shellcheck and actionlint are clean.

### Not verified
- **The workflows have never run on GitHub**, and nothing has been built for ARM64 yet. The first push and the first tag are the real test.
- A download from the real GitHub API, with or without a token.

## M9.8 — Status badges (D42)

**Acceptance:**
- every status renders correctly, with players only when fresh;
- hostile names render inert;
- hidden and unknown slugs are indistinguishable;
- the shields JSON shape is right;
- caching headers and ETag/304 work;
- over the limit you get `try later`, never a 429;
- nothing is logged with an IP;
- white text has ≥ 4.5:1 contrast on every badge color.

**Met. Closed 2026-12-08** after your review.

**Label tweak (your request, at closing):** the label background went from `#2b2d31` to `#3a3b40`, so badges stay distinct on dark pages. Measured (WCAG relative luminance):

| | before `#2b2d31` | after `#3a3b40` |
|---|---|---|
| white text on the label | 13.8:1 | 11.2:1 |
| label vs GitHub dark `#0d1117` | 1.37:1 | 1.69:1 |
| label vs a white page | 15.2:1 | 11.2:1 |

- A new unit test asserts white text ≥ 4.5:1, ≥ 4.5:1 against white and ≥ 1.6:1 against `#0d1117` (and lighter than before), and ≥ 1.5:1 against every status color, so the two halves stay separate.
- Not reached on purpose: WCAG's 3:1 for non-text edges against `#0d1117`. A gray that light is almost the gray status color, and "dormant" and "not listed" would turn into one block.
- The browser check now renders every state on `#ffffff` and on `#0d1117` (instead of our own theme backgrounds); screenshots `badges-light.png` and `badges-dark.png`. 894/894.

Decisions (yours, 2026-12-08): a separate badge bucket of 3600/IP/hour with a gray `try later` (200, max-age 60) when exceeded; `dormant` for dormant listings; `not checked yet` for never-checked apps; darker badge-only shades, with a contrast test.

### Verified
- fmt and clippy clean; **376 tests pass** (255 unit, 121 integration; 17 new: 6 unit in `web/badge.rs`, 11 in `tests/badges.rs`, plus edit-page assertions in two flow tests).
- **Statuses** (fixture apps through the real routes, SVG and JSON):
  - Aardwolf `up · 212 online` (fresh MSSP); Neon Undercity `up` (its 88 players are 5 h old); pixelwar `up` (SSH, D23);
  - ssh-chat `degraded`, Level 29 `down`, Old Gods `dormant`, nullspace `not checked yet`, an unknown slug `not listed`;
  - colors per status in both formats.
  - Unit tests also cover `0` players (`up`, not "0 online"), players with degraded (not shown) and the title text.
- **Not listed:** hidden, verifying and rejected listings give a byte-identical SVG to a slug that never existed, with no slug or name in it.
- **Hostile name** (stored raw, to test the output side): no `<script>`, no second `<svg>`, exactly one `<title>`, and the escaped text in the title only. The drawn message is unaffected, and the JSON has no name at all.
- **SVG shape:**
  - an `<svg>` root, height 20, `role="img"`;
  - no `<script>`, `<style>`, `href`, `<image>`, `<foreignObject>`, `url(`, `@import` or event-handler attributes;
  - the width matches the measured layout;
  - every message we produce uses only measured characters.
- **JSON:** exactly `cacheSeconds`, `color` (hex without `#`), `label`, `message`, `schemaVersion: 1`.
- **Caching:** `public, max-age=300` for the SVG, the JSON and `not listed`. A strong ETag (24 hex digits of SHA-256) gives 304 with an empty body; different badges have different ETags. No `Set-Cookie`, no `Vary: Cookie`, `nosniff` set.
- **Rate limit** (with a pinned rate-limit clock: 3600 requests take seconds, and a real clock refills one token per second): 3600 badges, then `try later` as SVG and JSON with 200 and `max-age=60`. `/listings.json` still answers (its own bucket).
- **Privacy:** badge requests carrying a client address (203.0.113.77) were run with a TRACE-level log capture; the address never appears. The handler does no session lookup and logs nothing per request; `counters (last 5 min)` gains `badges=`.
- **Contrast** (computed in a test): white on `#3a3b40` (label; `#2b2d31` before the tweak), `#2f7d4f` (up), `#8a5f12` (degraded), `#b23b31` (down) and `#62666e` (gray) are all ≥ 4.5:1. The site's `#a8761c` is asserted to fail, which is why the badge has its own shade.
- **Pages:**
  - The app page Badge section has the preview at its exact size, with the served title as alt text, plus the Markdown and HTML snippets (exact text) and the JSON link.
  - The owner's edit page shows the section for a live listing (preview in a fixed 20 px box), and not for a verifying one.
  - `/about` has a "Status badges" section; `llms.txt` lists both URLs.
- **Browser check 894/894:**
  - The preview loads at its declared size (194×20) at 1280/768/375 in light and dark, with no overflow.
  - All 7 states render as `<img>` on light and dark pages; screenshots `badges-{light,dark}.png`.
  - Small phones (320/340/360) caught overlapping Copy tap areas between the two snippet rows; fixed as in "Try one now".
  - The WCAG 2.5.3 audit covers the snippet buttons too.
- **Lighthouse** on `/a/aardwolf`: 100/100/100/100 on mobile and desktop, CLS 0, no failing audits.

### What exists
- `src/web/badge.rs`: `for_row`, `not_listed`, `try_later`, `svg`, `shields_json`, `width`, `section` (the Badge section), and the colors.
- `src/web/badge_widths.rs`: generated by `scripts/measure_badge_font.mjs` (Verdana 11 px per character, Geist Mono 11 px advance). The table is `#[rustfmt::skip]`, so regenerating gives a byte-identical file (checked).
- Route `GET /badge/{file}` (`.svg` / `.json`; any other name is the normal 404 page).
- `rate_limit::Action::Badge` (`BADGE_PER_HOUR` = 3600) and `metrics::badge_served`.
- The Badge section on `/a/<slug>` and on `/a/<slug>/edit` (live and dormant only); CSS `.badge`, `.badge-preview`, `.snips`.
- `/about` "Status badges"; the `llms.txt` line; SPEC §12.1, §14.3, §21 (M9.8), D42; README dev tools.
- No new crates (the ETag uses `sha2`, already a dependency).

### Assumptions
- `up · N online` only when N > 0; with 0 the badge says `up`.
- Players are shown only with `up`, never with `degraded`.
- The badge title uses the name after `clean_line`, cut at 80 characters.
- The label sits on a neutral gray (`#3a3b40`), square corners, no gradient (our design rules); shields.io styles are available through the JSON.
- The edit page preview has no width attribute (the page has no listing row); its box is a fixed 20 px tall, so nothing shifts.
- Any file name under `/badge/` other than `.svg`/`.json` is the normal 404 page (it isn't a slug question).

### Known gaps
- **The badge fonts are system fonts.** An `<img>` can't use our web fonts: the label shows in the viewer's monospace font and the message in Verdana or similar, with `textLength` keeping the layout exact. That's why the preview differs slightly from the site's typography.
- **GitHub's image proxy (camo) caches on its own terms.** In READMEs a badge can lag a status change by more than our 5 minutes. That's outside our control.

## Pre-launch fixes (your list, 2026-12-07, after closing M9.7)

### 1. The flaky rate-limit test, made deterministic
- **Cause:** every rate-limit check took the wall clock (`now() as f64`). When a test's two requests fell on either side of a second, the bucket refilled 1/3600 of a token, and `Retry-After` was 3599 instead of 3600.
- **Fix:** `AppState` has an injected clock for the rate limits (`Clock`, the wall clock by default; `with_clock` replaces it). All five call sites (submit ×2, like, login, claim verify, `/listings.json`) use `state.rate_now()`.
  - The flow-test harness pins it: it starts at the harness's creation time and moves only when a test advances it.
- **The test is now exact and covers the refill to the second:**
  - Retry-After is 3600 for submit and 1800 for login;
  - after +1799 s login is still refused with `Retry-After: 1`;
  - after +1 s it's allowed;
  - after 3600 s in total a submit is allowed again.
- **Run 50 times in a loop:** the whole `flow_tests` module (all its tests in parallel, as in a normal run) passed **50/50**, and this test passed in every run (about 5 minutes).

### 2. Copy buttons: label in name (WCAG 2.5.3)
- **The problem:** the name was `aria-label="Copy: <command>"` while the visible text reads "<command> Copy". The name didn't contain the visible text in order, which failed wherever "Copy" is always shown (app pages, guides, touch).
- **Fix:**
  - **No `aria-label`.** The name is the button's own visible text, "<command> Copy" (a space between the two in the markup; "Copy" is no longer `aria-hidden`; before JS it's `hidden`, so it's neither shown nor announced).
  - With Private connect on, the name follows the private command automatically.
  - On mouse devices "Copy" is hidden until hover with `opacity` (and `pointer-events: none`) instead of `visibility`, so it stays in the name while invisible; it looks the same as before.
- **Verified:**
  - The browser check now reads each copy button's **computed accessible name from Chrome's accessibility tree** (CDP `Accessibility.getPartialAXTree`). It asserts the name is exactly "<command> Copy", contains the visible text, and has no `aria-label`.
  - Covered: `/`, `/muds`, `/apps`, two app pages and two guides, at 1280 (hover, label invisible) and 375 (touch); the app page logged in; and with Private connect on (the name is the private command). For example, 45 buttons on `/` all pass.
  - Lighthouse accessibility is 100 on `/`, `/muds`, an app page and two guides, mobile and desktop, with no failing audits.
  - Lighthouse's `label-content-name-mismatch` audit now reports *not applicable* rather than *pass*: it only examines elements with an `aria-label`, and the copy buttons no longer have one. The CDP audit above is the actual check.
- **Test updated, with the reason:** `likes_are_plain_text_and_copy_buttons_start_inert` pinned the old `aria-hidden="true"` markup, which is what this fix changes. It now checks `<code>…</code> <span class="cp" hidden>Copy</span>` and the absence of `aria-label`.

### 3. systemd is the recommended install
- **README:**
  - "3. Deploy with systemd (recommended)" now comes first, adding a status/journal check after `enable --now`; Docker Compose follows as "Alternative".
  - The intro says why systemd: no restart loops, IPv6 addresses kept, a locked-down unit.
  - Settings, Litestream and upgrade instructions lead with systemd. **Upgrading now reinstalls the unit files** (this release changed `ttyd.service`).
- **SPEC §19** says the same.
- **Launch checklist** reordered for systemd (16 steps, the slow DNS/PTR first). It adds an explicit check that a wrong `TTYD_DB_PATH` leaves the unit *failed* with exit 78 and not restarting (via `systemctl edit`, then `revert`), and uses `sudo -u ttyd env …` for the Start here commands.

### Verified
- fmt and clippy clean; **359 tests pass**.
- Browser check **881/881**, logged in and out, including the new label-in-name audits.

## Launch safety and the < 360 px home page (your requests, during M9.7 review, 2026-12-07)

### Database safety (required before launch)
- **`ttyd init`** (new) creates a database at `TTYD_DB_PATH` and applies every migration. It refuses if the file exists, or if a stray `-wal`/`-shm`/`-journal` does (SQLite would pick it up). It never touches either.
- **Prod never creates a database.** With `TTYD_ENV=prod`, `ttyd serve` (also with no subcommand) and `ttyd migrate` open the file as existing.
  - If it's missing they stop with `database not found at <path>; run `ttyd init` for a first deploy`, before anything else (secrets included).
  - **They exit with code 78** (`EX_CONFIG`), and the systemd unit has `RestartPreventExitStatus=78`, so it stops instead of restarting every 2 s.
  - `import` and the other commands use the same message.
  - Dev still creates the database on demand.
- **Startup warning:** after migrating, if the database has no `live` apps, `serve` logs `THE DATABASE HAS NO LIVE APPS (<path>)…` as a `warn` and also prints `WARNING: …` to stderr.
  - The message says this is expected on a first deploy until the imported apps pass their checks; otherwise TTYD_DB_PATH is wrong or the data was lost, and the operator should restore.
  - It's skipped in fake-data mode.
- **README:**
  - Docker uses `docker compose run --rm ttyd init` instead of `migrate`.
  - systemd creates `/var/lib/ttyd` and runs `ttyd init` and `ttyd import` as `ttyd` *before* `enable --now`.
  - Both steps explain the "database not found" error ("on a running server: restore, don't init").
  - "First data and checks" explains the startup warning; "Upgrading" says upgrades never use `init`; local dev uses `ttyd init`.
- **Tests** (`tests/startup.rs`, 7 tests; the CLI ones run the real binary in a temp working directory with a cleared environment, so no `.env` or shell variable can leak in):
  - prod refuses a missing database with the exact message and creates nothing, not even the directory; dev creates it; prod opens an existing one;
  - `init` creates a migrated database; a second `init` fails and leaves the file byte-for-byte unchanged; a lone `-wal` is refused and left alone;
  - the warning appears for zero live apps (verifying and dormant don't count) and goes away with one live app;
  - CLI: `serve`, bare `ttyd` and `migrate` in prod with a missing database exit **78** with the message and write nothing; `init` then `init` again; prod `migrate` on the new database; only the database files exist in the temp dir;
  - CLI: `serve` on a new database prints `WARNING: THE DATABASE HAS NO LIVE APPS` (it starts on port 0 and is killed after).

### Tests and dev tools write only to their temp dirs or explicit paths
- **`tests/write_lint.rs`** (4 tests):
  1. Only `src/main.rs` uses `config.db_path` or calls `term::start` (which creates the SSH host key at the configured path). No test, and no library code a test calls, can reach `TTYD_DB_PATH`, `TTYD_SSH_HOST_KEY` or their `./data/...` defaults.
  2. In test code (`tests/`, `src/**/*tests*.rs`, and everything after `#[cfg(test)]`), every call that creates, writes, renames or deletes files or databases must use a name bound to `tempfile::tempdir()`, or derived from one, within the same function. Otherwise it needs a reviewed `// write-lint:` note. There are two such notes, both helpers whose callers pass their tempdir: `backup.rs` `source()` and `migrations.rs` `db_at_version_7()`.
  3. Scripts write only to their output argument or their own temp profile; `check_fonts.py` writes nothing.
  4. A self-test proves the lint flags a write to a fixed path, a name that's a temp dir only in another function, and an unannotated helper parameter.
  - The first version tracked names per file and passed vacuously. It's now per function.
- **What I found:** every existing test already wrote only inside its tempdir. The implicit writes were in dev tooling, now fixed:
  - `ttyd dev-login` wrote to the default `./data/ttyd.sqlite` when `TTYD_DB_PATH` wasn't set. It now refuses unless `TTYD_DB_PATH` is set (shell or `.env`).
  - `browser_check.mjs` defaulted to `./shots`; it now defaults to a new temp dir and prints it.
  - `make_og_image.mjs` always wrote `static/og.png`; the output path is now a required argument.
- **Not changed (your decision, 2026-12-07):** the normal dev commands (`ttyd init/migrate/import/serve` without `TTYD_DB_PATH`) keep `./data/ttyd.sqlite` as the dev default.

### Docker restart policy
- `deploy/compose.yml`: `ttyd` now has `restart: on-failure:3` (Caddy and Litestream keep `unless-stopped`). A missing database (exit 78) or any other failing exit is retried at most 3 times, then the container stays stopped. Validated with `docker compose config`; the README explains how to see the reason and start it again.
- **Not tested here:** how `on-failure` behaves across a host reboot or a Docker daemon restart. It's on the launch checklist.

### Home page < 360 px (optional, done)
- On the home page below 360 px the "Also in your terminal" line is hidden; the footer still shows `ssh tty.directory`.
- It's pure CSS keyed to the visible home heading, so after an in-place switch to a category the line comes back, and returns to hidden on All. The browser check tests both.
- Rows above the fold on `/`, logged out (fixture): **320×568: 1 → 2; 340×640: 2 → 4; 360×640: 3** (unchanged, the line still shows at 360). Category pages are unchanged (they keep the line).

### Verified
- fmt and clippy clean; **359 tests pass** (249 unit, 110 integration; 11 new).
- Browser check **862/862**, logged in (two admin sessions, one with a 39-character login) and out, including the new home-page and tab-switch checks.

## Small-phone layout fix (your hand check at ~340 px, during M9.7 review, 2026-12-07)

**Your report:** the header nav overflowed ("Log in" clipped), and on the `ssh tty.directory` line Copy overlapped "How to connect", which wrapped to two lines.

### What changed (CSS unless noted)
- **Header, < 400 px:**
  - no "·" separators;
  - the nav wraps below the wordmark when both don't fit (at 320, and when logged in), and is never clipped.
  - The login was meant to be cut at 10 characters with "…", but the "…" never showed, because phones make nav links `inline-flex`. It is now an `inline-block` that is still 44 px tall; the full login is in its `title`.
- **Terminal line, < 400 px:**
  - the command and Copy never shrink or wrap, and "How to connect" never wraps;
  - when "How to connect" doesn't fit beside them it moves to its own line, left-aligned. That happens at 320 and 340; at 360 and 375 it fits beside them.
  - **Deviation from your point 2 (own line for everything < 400 px):** forcing it at 375 cost the 4th list row at 375×667, measured at 3 rows on `/` and `/apps`. That breaks §12.4, so it only moves when it would otherwise overlap.
- **Touch Copy hit area:** on the terminal line and in "Try one now", the 44 px hit area now stays inside its own line instead of reaching 12 px into the links above and below. It overlapped the category guide link, "How to connect" when it wraps, and the guide's app names.
- **`app.js`:** the submit-form helper ran on any `form.appform`. The admin Feature form (`/admin/a/<slug>`) uses that class only for its layout, so the helper threw and stopped the rest of the script there, Copy included. This bug dates from M8; the helper now runs only when the form has the submit form's fields.

### Verified
- **Browser check 825/825**, logged out and logged in. The logged-in runs use two admin dev sessions, one with a 39-character login, the longest GitHub allows.
- **New: 320×568, 340×640 and 360×640, light and dark.** Logged out, the pages are:
  - `/`, the four category pages, two app pages;
  - `/guides` and two guides, `/stats`, `/about`, `/about/connect`;
  - `/submit` (the log-in prompt), `/privacy`.
- Logged in, the pages are `/`, `/muds`, an app page, a guide, `/submit`, `/me`, `/admin`, `/admin/a/<slug>`, and the edit and claim pages. With the 39-character login: `/`, `/me`, `/admin`.
- Each of those asserts:
  - no horizontal overflow;
  - nothing cut by the viewport edge (cuts by an ancestor that clips on purpose, like an ellipsis, are allowed);
  - **no two tap targets overlap**: per line fragment, clipped to what is visible, and ignoring elements with `pointer-events: none` (the touch `.cmd`, where only Copy takes taps);
  - the terminal command + Copy and "How to connect" never wrap.
- **375×667 still has ≥ 4 rows** on `/` and on every category page.
- **Rows above the fold at small widths (reported, not asserted):**

  | | `/` | `/muds` | `/bbs` | `/apps` | `/pubnix` |
  |---|---|---|---|---|---|
  | 320×568, logged out | 1 | 2 | 2 | 2 | 2 |
  | 340×640, logged out | 2 | 4 | 3 | 3 | 3 |
  | 360×640, logged out | 3 | 4 | 3 | 3 | 4 |
  | 320 / 340 / 360, logged in, seed DB | 3 / 4 / 5 | 3 / 4 / 5 | | | |

  Logged out uses the fixture (43 apps, Start here and New this week shown); the logged-in DB has no Start here picks. At 320 the header and the terminal line each take a second line.
- fmt, clippy and the 348 tests pass.

### Note on the test database
During this check the local test copy `%TEMP%\ttyd-m97\lh.sqlite` turned out to be a new, empty database. It was created 2026-12-07 17:21 by the server's normal "create if missing" start, so the original file was gone by then.
- I tried to reproduce it and couldn't. Migrating a fresh copy of its pre-migration backup (3 → 8) kept every row, and three logged-in browser-check runs on that copy deleted nothing.
- No test reads the real `TTYD_DB_PATH`. The project's code deletes only `.partial` files and `pre-migrate-*` / `ttyd-*` snapshots in `backups/`.
- What deleted it is unknown. It was a disposable copy outside the repo; `data/m4-seed.sqlite` is untouched.
- Also found: sessions last 24 hours, so `dev-login` cookies from the day before no longer work (as designed).

## Sticky column headers (your request, during M9.6 review)

- Desktop only (≥ 1024 px): the list's column-header row is `position: sticky; top: 0` with the `--bg` background and its one hairline; `z-index: 1` so rows pass under it. Rows get `scroll-margin-top: 33px` (header plus hairline), so deep links (`/#slug`) and j/k focus never land a row under the header. CSS only.
- Browser check **200/200** (6 new):
  - at 1280, after scrolling 1500 px the header is at y=0, sticky, opaque, with a 1 px hairline;
  - nothing else on the page is sticky or fixed;
  - the header's position is unchanged at scroll 0 (no layout shift);
  - not sticky at 768 or 375;
  - a deep-linked row lands just below the header (y=33).
- Checked visually in a scrolled 1280 dark screenshot.

## M9.6 — Raw TCP apps and the `app` kind (D38)

**Acceptance:** the tcp probe sends nothing and is classified like telnet; the migration keeps every row and link; the pre-migration backup is written, checked and required; a tcp app goes live end to end. **Met.**

### Verified
- fmt and clippy clean; **325 tests pass** (234 unit, 91 integration; 9 new). Browser check **194/194** against a migrated database.
- **tcp probe** (`liveness`): a talking and a silent server are both up, the server records **0 bytes received** in both cases, and a server that closes at once is down. The MSSP probe returns "no MSSP" for tcp **without connecting at all** (the fake server sees no connection).
- **Migration 0008** (`tests/migrations.rs`), on a database built exactly as a pre-M9.6 server left it (migrations 1–7 applied with their real checksums):
  - `ssh-app` becomes `app`, other kinds are untouched;
  - every row in all 12 related tables survives, owner and Start here rank included;
  - `PRAGMA foreign_key_check` is clean, foreign keys are on again, and cascades still work;
  - `tcp` is accepted afterwards and `ssh-app` refused.
- **Pre-migration backup:**
  - written as `backups/pre-migrate-8-<UTC>.sqlite`, integrity-checked, and it holds the *old* data;
  - none for a new database, none once everything is applied;
  - when the snapshot can't be written (a file where `backups/` should be), migration is refused with "backing up the database before migrating; not migrating" and 0008 stays pending, so `serve` doesn't start;
  - pre-migration snapshots older than 30 days are pruned by `ttyd backup`;
  - real run: `ttyd migrate` on the M8 scratch database (users, claims, audit rows) wrote and checked the snapshot, migrated, and both files pass `ttyd check`.
- **End to end** (flow test):
  - a raw TCP app submitted through the real form (kind `app`, protocol `tcp`, multi-user left empty) goes live via the real scheduler, with **0 bytes received** by the fake server;
  - its page shows `nc 127.0.0.1 <port>`, "Single-user" and no private connect;
  - the "Apps" tab works, and `/?kind=ssh-app` still filters to apps.
- **Unit tests:**
  - `Kind::from_input("ssh-app") == App`;
  - `default_port(Tcp) == None`;
  - tcp needs a port, defaults to single-user, and refuses `ssh_user`;
  - `nc` commands (always with the port; bare IPv6 works);
  - claims for tcp are DNS and HTTPS only (nothing in-band).
- **JS parity:** `?kind=ssh-app` and `?kind=app` give the same result on client and server.
- **Golden files:** 30 lines changed, all of them `ssh-app` → `app` (diffed against a copy taken before accepting).

### What exists
- `Protocol::Tcp` (`tcp`, `nc host port`, no default port); `Kind::App` (`app`) with `Kind::from_input` accepting `ssh-app` (forms, CSV, `?kind=`, terminal `k`).
- `migrations/0008_tcp_and_app_kind.sql`: `-- no-transaction`, SQLite's table-rebuild procedure with its own transaction and `foreign_key_check`.
- `db::migrate_with_backup` (used by `serve` and `migrate`), `db::applied_versions`, `db::pending_versions`.
- `backup::snapshot`, `pre_migrate_path`, `prune_pre_migrate`.
- **Form:** "App (game, chat, tool; over ssh, telnet or nc)" and "raw TCP (nc)". JS clears a usual port when you switch to tcp and presets single-user.
- "Apps" tab; `/about` scope text (ssh, telnet or nc; nothing that needs a browser or `curl`); `/about/connect` "nc (raw TCP)" note (Windows: Nmap's `ncat` or `telnet`).
- **Seed:** 23 `app` rows (17 renamed, plus FICS, FIBS, IGS, Multi-Trek, LibrePlanet Games and NetHack4 moved from `other`); `other` keeps Telehack, MapSCII and Blinkenlights.
- **README:** the upgrade section documents the pre-migration backup and what to do if it fails.
- SPEC §1.3, §4, §6.2, §8, §10, §11, §12.4, §17, §19, §21 updated. No new crates.

### Assumptions
- For tcp apps the port is required (no usual port), and the connect command always includes it, even 23.
- The pre-migration snapshot is named after the newest pending migration's version.
- Historical decision rows (D23, D25, D32) keep their original wording; D38 supersedes them where they mention `ssh-app`.
- The dev fixture has no tcp app (one would change every app count in tests and golden files); the tcp path is covered by the flow test and the unit tests instead.

## Design tweak (between M9.5 and M9.6)

- **`--fg-2` one step stronger** (commands, kind, uptime, taglines): light `#5c5f66` → `#50535a` (6.4 → 7.7:1 on the background), dark `#a0a3aa` → `#adb0b6` (7.8 → 9.05:1). `--fg-3` is unchanged (4.8 and 5.0:1), so the hierarchy stays. SPEC §12.3 updated.
- **Likes:** list rows show nothing at zero (screen readers hear "No likes"); the expanded row and app page say "No likes yet". The number sits in `span.lkc`, so app.js updates it cleanly. Tests: the row markup (an existing assertion that pinned the old markup was updated, since that markup is what changed), the zero case in the list, "No likes yet" on the app page. Browser check 192/192, including the row cell following a like (No likes → 1).
- **Mono font trial (not applied):** JetBrains Mono 2.304 and Geist Mono 1.9.2 from their official GitHub releases (both OFL), instanced to weights 400–500 and subset to the same 560 codepoints as our Plex Mono, with all OpenType features kept. Sizes: JetBrains 38.3 KB, Geist 29.3 KB, Plex 33.7 KB. Both pass `check_fonts.py` (tabular digits, … · ↓ −); they cover 488 and 459 of the 560 codepoints. JetBrains has code ligatures (`calt`), which our CSS already turns off.
  - Screenshots, from the 110-app scratch import with the new contrast: `screenshots/mono/{plex-mono,jetbrains-mono,geist-mono}-{1280-light,1280-dark,375-light}.png` plus `*-closeup-2x.png` of the Connect column.
  - Each was taken by swapping the file under `static/fonts/` on a local debug server, then restoring Plex Mono (SHA-256 verified).
- **Geist Mono applied** (your pick, D39): `static/fonts/GeistMono.woff2` (29.3 KB) with `GeistMono-OFL.txt`; Plex Mono removed.
  - Fallback metrics re-measured against Courier New: size-adjust 99.98 %, ascent 100.52 %, descent 29.5 %.
  - `check_fonts.py` OK; `og.png` regenerated with Geist Mono.
  - Lighthouse on the release build (110-app seed): 100/100/100 on `/` and an app page, mobile and desktop, **CLS 0**.
- **Start here grid:** borderless cards (name, then note) in rank order; 4 columns on desktop, 3 at 720–1023 px, 2 below 720 px with the first 4 picks.
  - On phones the notes are left out: with them only 3 list rows were visible at 375×667, and SPEC §12.4 requires 4 (the browser check caught it). Names wrap and are never truncated.
- **Uptime needs 24 hours of checks:** the list query returns no 30-day uptime until the app's first check is a day old (or it has daily figures from before yesterday).
  - The empty value follows everywhere: the list cell, `/listings.json` (`null`), `/api/status.json`, and the terminal ("collecting data").
  - The expanded row and app page say "Collecting data · 30 days"; an app with no checks at all still says "No uptime data yet".
  - Test: one app with an hour of checks, one with two days, checked in the list, the export and the app page.
  - The terminal details golden file changed one line: it now shows the list's figure, 99.9 %, instead of recomputing 100.0 % from the bars (the fixture's uptime is 99.98 %, and we never round up to 100).
- **Copy on a phone** (browser check, new): at 375 px with touch emulation, the row with the most-truncated command (`telnet discworld.starturtle.net 4242`, 15 px cut off) is tapped with a real touch event, and the clipboard holds the full command.
- Browser check **194/194**; fmt and clippy clean; all tests pass.

## M9.5 — Seed growth

**Acceptance:** ≥ 100 live listings from the seed, every kind represented, facts only, every row probed, your review before anything was added. **Met:** all 110 seed rows reached live through the normal 3-check verification on a scratch import (0 rejected).

### Verified
- **Candidates:** 118 researched (in addition to the 17 existing rows). Each went through `ttyd import --dry-run` against a scratch DB already holding the old seed, then two `ttyd probe-csv` passes about 30 minutes apart (not the hour I'd planned), which agreed on every row.
  - 94 live; 24 rejected: timeouts, dead DNS, failed TLS guesses, and `hellmoo.org`, refused by `net_guard` because it publishes a link-local IPv6 address.
  - Homepages are listed only if they answered HTTP 200 (checked with curl and Node, since Windows curl's revocation check gave false failures); 14 rows have none.
- **Your review** (2026-12-06):
  - DuneMUD keeps only plain telnet (6789), with terminal notes "TLS on port 6788" (the TLS port verified live with a valid certificate);
  - FurryMUCK and SpinDizzy MUCK carry "Adult areas, 18+" and are never featured;
  - the Crawl servers carry their published guest login ("Guest login: joshua");
  - no other drops.
- **The seed:** `seed/sample.csv` has 110 rows (17 old + 93 new), with the optional new `terminal_notes` column.
- **Real import** on a scratch DB with probes on: 110 created; after 8 minutes **110 live** (109 up, 1 degraded), 23 with fresh MSSP player counts. The headline switched to "1,004+ people online right now across 110 live apps".
- **Live per kind:** mud 46, pubnix 23, ssh-app 17 (4 single-user), bbs 15, other 9 (streams, games and oddities).
- **Start here:** your 8 picks applied with `ttyd feature` on the scratch import. They show on the web page and the terminal welcome screen. The exact commands for production are in the launch checklist.
- `/about` has your sentence: "Up means the server answered; MUDs that report MSSP also confirm their identity."
- fmt and clippy clean; all tests pass.
  - `second_import_is_all_duplicates` now resolves every seed host by reading the seed file (it would have failed only because its fake resolver knew just the old 17 hosts; it still checks that every row validates and imports).
  - New test: `terminal_notes` is imported and optional.

### What exists
- **`ttyd probe-csv <file> [--concurrency 4]`**: one liveness check per row, plus MSSP for telnet, through `net_guard`. Rows are grouped by host, at most 4 hosts are probed at once, connections within a host run in turn 1 s apart, and nothing is written. The output is tab-separated.
- **`import::parse`:** shared by `import` and `probe-csv`, so both judge rows identically.
- **The CSV column `terminal_notes`** is optional; ten-column files still import (§17).
- The candidate files, probe outputs and review table stay in the scratchpad (not committed).

### Assumptions
- Facts came from the operator's site or the server itself; directories (the NetHack and Crawl server lists, the tilde.team wiki, a search for SSH games) were used only to discover names, with about 10 of the wiki's 45 tildes taken (EU database rights).
- Tags were chosen from our curated list using facts on the operator's site.
- NetHack and Crawl servers are `ssh-app`; FICS, FIBS, IGS, Multi-Trek and the telnet game servers are `other` until M9.6 moves game servers to `app` (your decision 3).

## M9 — Privacy, hardening, deploy

**Acceptance:** Lighthouse targets met (report the numbers); the CSP produces no violations; a fresh VPS deploy following only the README works. Plus D35 (findability) and your point 2d (restore tested). **Met here except the VPS deploy, which is your hand check.**

### Verified
- `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo test`: **311 tests pass** (227 unit, 84 integration; 19 new).
- **Lighthouse 12** (headless Edge, release build, `data/m4-seed.sqlite` copy):

  | Page | Mobile perf / a11y / best practices / SEO | Desktop | CLS | LCP mobile / desktop |
  |---|---|---|---|---|
  | `/` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 | 1.66 s / 0.37 s |
  | `/a/aardwolf` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 | 1.66 s / 0.37 s |
  | `/about` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 | 1.66 s / 0.37 s |
  | `/privacy` | 100 / 100 / 100 / 100 | 100 / 100 / 100 / 100 | 0 | 1.66 s / 0.37 s |
  | `/submit` (logged out) | 100 / 100 / 100 / 63 | 100 / 100 / 100 / 63 | 0 | 1.66 s / 0.37 s |

  `/submit`'s SEO 63 is its `noindex` (a login prompt shouldn't be indexed), not in the §12.10 targets.
  - **Found by Lighthouse and fixed:** the first run gave `/` accessibility 99. The list had ARIA table roles on `main`, `ul` and `li` (`aria-allowed-role`), and the sort state was `aria-sort` on spans.
  - Now it's a plain list (each cell already reads on its own, as M2 intended), with the active sort as `aria-current` plus "Sort by" screen-reader text.
  - One existing test assertion checked the old `aria-sort` markup and now checks the new markup; the reason is in the test.
- **Budgets** (`cargo test`, served with gzip):
  - `/` at 500 apps: 21.0 KB gzipped (limit 60);
  - JS: 7.5 KB (limit 15); CSS: 7.1 KB (limit 15);
  - one JS file, one CSS file, two preloaded fonts.
- **Render time**, release build on this machine, 500 fixture apps, 1,000 requests: **p50 7.3 ms, p95 9.2 ms**, p99 23.4 ms (target p95 ≤ 20 ms on the VPS; the README has the command).
- **Browser check: 192/192** (debug build). New: `/privacy` at 1280/768/375 in light and dark without overflow or CSP/console errors; the footer licence line. Its `aria-current` sort check replaces the `aria-sort` one.
- **Findability (D35)** (`tests/findability.rs`):
  - the sitemap is well-formed XML, contains exactly the live and dormant listings (not verifying, rejected, hidden or banned-submitter ones) and the static pages, with `lastmod`;
  - `/listings.json` has the licence, the same listings, `status` and `last_checked_at` on every listing (null before the first check), the connect command, `verified_owner`, and **no logins anywhere**;
  - the 61st download in an hour gets 429;
  - `robots.txt` allows everyone, with private paths excluded and the sitemap listed;
  - `llms.txt` has the licence, the export and the freshness note;
  - JSON-LD: `SoftwareApplication` on app pages (with status, `last_checked_at`, connect), `Dataset` with the licence and download on `/` and `/about`;
  - **a name of `</script><script>alert(1)</script><!--` can't break out**, and the JSON still round-trips;
  - the licence appears in the footer of every page, on `/about` and in the feed's `<rights>`; the consent line is on the submit and edit forms.
- **Hardening:**
  - every response type (HTML, JSON, text, XML, 404) carries CSP, nosniff, Referrer-Policy, `Permissions-Policy` and `Cross-Origin-Opener-Policy`;
  - a body over 64 KB gets 413;
  - a 30 s request timeout;
  - a styled 500 page with no details;
  - SIGTERM handled: `docker stop` took 0.9 s, exit code 0, "shutting down" logged.
- **Privacy:**
  - `/privacy` covers what's stored (and not), cookies, retention incl. backups ≤ 30 days, deletion, legal basis, contact, and IMY;
  - **log lint:** every `tracing` call in `src/` is parsed and none logs an IP, peer, token, password, secret, CSRF value or cookie.
- **Backups:**
  - `ttyd backup`: the copy is checked, names sort by time, exactly 14 are kept, no partial files remain, and a corrupt file fails the check;
  - `ttyd check <file>` runs the integrity check;
  - in-process restore test: back up, restore to a scratch dir, integrity check, serve, and the app page shows.
- **Container smoke test (Docker Desktop):**
  - The image builds and runs as uid/gid 10001.
  - `migrate`; `import` of the 17-app seed (DNS through `net_guard`); `serve` in prod mode with JSON logs and HSTS.
  - `ssh -p 12200` from the host shows the welcome screen; telnet answers in the container.
  - **Litestream 0.3.13 with `deploy/litestream.yml` replicated to an S3 API** (SeaweedFS standing in, since MinIO no longer publishes public images) and **restored into a fresh volume**. `ttyd check` passed on that copy and on the nightly snapshot, a second ttyd served the restored database (`/healthz` ok), and `import --dry-run` found all 17 apps as duplicates.
  - The restored server made a new SSH host key, which is exactly why the README says to restore the key first.
- `docker compose config` accepts `deploy/compose.yml`.

### What exists
- Routes: `/privacy`, `/sitemap.xml`, `/robots.txt`, `/llms.txt`, `/listings.json` (cached 60 s, rate-limited per IP). JSON-LD via `Head.json_ld`; `web/findability.rs` holds the only escaping function. Footer: Data link and licence line. Consent line on the forms.
- `web/mod.rs`: new headers, `DefaultBodyLimit` 64 KB, `TimeoutLayer` 30 s, the 500 page, `shutdown_signal` (Ctrl-C or SIGTERM).
- `src/metrics.rs`: the §18 counters (probes ok/failed by kind, sessions, submissions, 429s), logged every 5 minutes and reset.
- `src/backup.rs` with `ttyd backup <dir> [--keep N]` and `ttyd check <file>`.
- `Dockerfile` (`rust:1.94-slim-bookworm` build stage, `debian:bookworm-slim` runtime), `.dockerignore`.
- `deploy/`: `compose.yml` (ttyd, Caddy 2.8.4, Litestream 0.3.13 on a fixed subnet so only Caddy is a trusted proxy), `Caddyfile` / `Caddyfile.docker` (access log off), `litestream.yml` (7 days), env templates, `systemd/` (ttyd, litestream, ttyd-backup service and timer).
- `README.md`, rewritten as the deploy guide: DNS and reverse DNS, the sshd move with lock-out precautions, secrets, Docker and systemd paths, first checks, uptime monitoring, the three backup layers, encryption, the host key, restore and a restore drill, upgrades, logs, the render-time command, the configuration reference, troubleshooting.
- CLAUDE.md: the D35 JSON-LD exception (from the previous step). The template lint allows exactly that one line.

## Assumptions

Simplest-option choices made under CLAUDE.md rule 4:

- **M9:**
  - `lastmod` in the sitemap is the listing's `updated_at` (content and state changes), not status changes.
  - `/listings.json` and `/sitemap.xml` are rebuilt at most once a minute; `robots.txt` and `llms.txt` are cacheable for an hour.
  - The export limit is a constant (60 per IP per hour), not a setting.
  - The export includes dormant listings (they're public), with `state`.
  - The audit log keeps the login named in each entry for its year, also after account deletion (legitimate interest in abuse records); `/privacy` says so.
  - The JSON-LD type is `SoftwareApplication` (closest schema.org type for a networked app), with connect details as `additionalProperty`.
  - Nightly snapshots are named with a full UTC timestamp (`ttyd-20261206T031500Z.sqlite`), so a second run on the same day doesn't overwrite the first.
  - Unhiding by an admin re-verifies (from M8) and now also counts in the counters as normal probes.
  - The terminal's per-session logging is unchanged (debug only, no IPs).

- **M8:**
  - Claiming needs only a non-banned account (no 30-day account age): it proves control of the server, which is the stronger signal.
  - The verify limit (10 per claim per hour) uses the in-memory limiter keyed by `HMAC(salt, "claim:<id>")`, so it resets with the daily salt like the per-IP buckets.
  - The SSH checks use the user name `tty-directory` for `none` auth and send our probe identification string.
  - A verified claim that is cancelled (blocked, superseded, owner proof back) is spent: the claimant needs a new token.
  - When a listing has no owner (released, or the owner deleted their account) a new claim makes the user owner at once; any pending transfer on it is cancelled (`claimed_by_other`).
  - An endpoint change cancels pending transfers on the app (they were proven on the old address). Keeping ownership logs `owner_endpoint_verified`.
  - Releasing ownership also lifts an owner-set dormant state, so the normal §5 rules apply again.
  - An admin editing the endpoint of an owned app gets the same ownership-follows-proof rule as the owner.
  - Admins get the owner settings (live/dormant, MSSP, release, delete) on every listing.
  - The owner (not only the submitter) can see the verification status page and the "not public" notice of a hidden app, including the admin's reason.
  - `owner_state` and `probe_opt_out` changes are audit-logged too (they're owner actions on a listing).
  - Admin user search is by login prefix, app search by substring of slug or name; at most 50 results each.

- **M7:**
  - The rate-limit HMAC salt is derived from `TTYD_SESSION_KEY` and the UTC day, not random, so it's the same across restarts within a day. Buckets themselves are in memory.
  - A logged-in user who visits `/login` is sent straight back (no new GitHub round trip).
  - Pages vary on `Cookie`; pages for a logged-in viewer are `private, no-cache`.
  - `/a/<slug>` for a verifying or rejected app shows its submitter (and admins) a short notice linking to the status page; everyone else gets the 404.
  - An edit of a live app that keeps the endpoint stays live. An edit that starts a new round counts toward "verifying at once" (admins exempt).
  - The per-IP submit bucket also covers edits.
  - `/submissions/<id>` is visible to the submitter and admins only; others get 404.
  - The Like count after a toggle uses the listing's eligibility rule (§10).
  - In fake-data mode the Like control shows the count only (fixture apps aren't in the DB).
  - `ttyd dev-login` users get negative ids (`-1 - hash(login)`), so they can't collide with GitHub ids.

- **M6.5:**
  - The terminal `m` setting is per session and off at the start of every connection. It filters when a list is built, so toggling it doesn't change the list on screen until the next `l`/`s`/`k`/`new`.
  - `r` with `m` on picks only among multi-user apps that are up.
  - Accepted CSV values for `multi_user`: yes/no, y/n, true/false, 1/0 (any case).
  - Busiest now is unchanged: it only ever contains MSSP apps, which are multi-user in practice.

- **M6:**
  - Start here notes are at most 32 characters, exactly the room at 80 columns. At 60 columns they're cut at a word boundary.
  - In the terminal, a pick with no note and no MSSP genre has an empty note column; the web shows the kind.
  - Migration `0004` was changed in place (48 → 32) before any persistent DB ran it: your server was still the older build, and the side runs predate the migration.
  - Every view title, not just the welcome, is underlined with `=`.
  - Without a PTY (`ssh -T`), the server doesn't echo; the client's terminal does.
  - One session channel per SSH connection, so the session limits can't be bypassed by multiplexing.
  - The per-IP limit is per exact address; IPv6 isn't grouped by /64.
  - Over the limit, SSH shows the reason as the auth banner and refuses auth; telnet prints it and closes.
  - The SSH identification string is `SSH-2.0-ttydirectory`.
  - The details view's `Web` line uses `TTYD_BASE_URL`.
  - Right-now sections are recomputed with every 30 s snapshot, not on a separate 60 s timer.
  - Sessions aren't logged per connection at info level (debug only, without IPs). IP hashing is M9.

- **M5:**
  - "Claim this listing" is left out until M8 and "Submitted by" until M7, so neither links to a page that doesn't exist yet.
  - Uptime bars get hover tooltips (SVG `<title>`) plus a hidden data table for screen readers. The bars aren't keyboard-focusable.
  - On phones, Start here shows names only in a two-line clamp and New this week is one line, which keeps ≥ 4 rows in the first viewport at 375×667.
  - Expanding a row doesn't change `location.hash`; only incoming `/#slug` links are handled.
  - The expansion HTML is fetched from our own `/a/<slug>/fragment` and inserted with `innerHTML`. It's server-escaped maud output from the same origin, under the same CSP.
  - The dev fixture synthesizes details (days, samples, descriptions, owners) so every state can be seen without probes.
  - `og.png` is regenerated by hand with `node scripts/make_og_image.mjs static/og.png` if the wordmark or sentence changes (the output path is required since M9.7).
  - Feed entry text is `type="text"`.

- **M4:**
  - MSSP window: 4 s for `WILL MSSP` (§6.3), then 3 s for the data after `DO MSSP`. A server that offers but never sends counts as "no MSSP", quietly.
  - MSSP probes never affect liveness or status; only liveness checks do.
  - When MSSP stops being offered, the old `app_meta` row stays, and its player count stops counting after 1 h (the freshness rule).
  - `WEBSITE` is stored as published (sanitized, capped). It's validated as an http(s) URL only when displayed (M5).
  - First MSSP probes of live apps are spread over 60 s at startup, like liveness.
  - Mobile: on touch devices only the "Copy" label takes taps; the name link and the copy label each keep a 44 px hit area by extending into neighbouring non-interactive space.

- **M3:**
  - telnet: if the overall 5 s budget has less than 3 s left after connecting, the quiet window is shortened to what's left.
  - Addresses are tried in order (IPv4 first) within one 5 s budget; no parallel "happy eyeballs".
  - `tls_note` is updated only on successful checks (a failed check keeps the last known note). Values: `untrusted` (unknown issuer, including self-signed), `expired` (also not-yet-valid), `name-mismatch`, `invalid`.
  - A rejection's `state_reason` is the message of the failure that decided the verdict (sanitized, ≤ 200 chars).
  - First checks of already-known apps are spread over 60 s at startup; newly added verifying apps are checked immediately.
  - The status refresh never changes row visibility, even if a status filter is active. The new status applies on the user's next filter action (no layout movement, §12.8).
  - `TTYD_DEV_FAKE_DATA=0` means off (same as unset); the error messages say how to fix a fake-data/probes conflict.
  - The listing is cached for 30 s (§12.10), so a probe result reaches the page within ≤ 30 s plus the 60 s client poll.

- **M2:**
  - The list is a `<ul>` of rows, not a `<table>` (§12.11): a table restacked on mobile loses its semantics in Safari, and every cell reads on its own ("212 online", "99.4% uptime, 30 days", "42 likes").
  - The header online clause ("N+ people online right now across") is omitted when no app has fresh player data, rather than showing "0+".
  - Kind tabs are exactly "All · MUD · BBS · SSH · Pubnix" as specified: apps of kind `other` appear only under All.
  - "Newest" has no header (no Added column) but keeps working via `?sort=newest`.
  - The Filters disclosure is a checkbox + label (works without JS; the toggle never moves when it opens). It shows " · N" when hidden filters are active.
  - The terminal-line commands are the literal `ssh tty.directory` / `telnet tty.directory` (the product's addresses), not derived from `TTYD_BASE_URL`, so dev shows the production commands.
  - "≥ 4 rows at 375×667" holds for the fixture's first rows (mostly without taglines). With taglines on every top row it would be closer to 3½; real imports have no taglines at first.
  - Likes are hidden in stacked rows on < 720 px (§12.9 doesn't list them); Likes stays available as a sort.
  - The TLS hint ("Use a MUD client with TLS…") is the `title` of the TLS label in the collapsed row; it gets visible text in the expanded view (M5).
  - Connect commands that don't fit are cut with an ellipsis (a command can't be cut at a word boundary without silently dropping the port); copying always copies the full command. Taglines use one-line `line-clamp`, so the ellipsis follows the last whole word with no space.
  - Dark mode follows `prefers-color-scheme` only (no toggle; the spec doesn't ask for one).
  - Mono text has ligatures disabled so commands look exactly as typed.
  - Search query is capped at 100 characters on both sides.

- The package and binary are both named `ttyd`. (FYI: tsl0922/ttyd is an unrelated, well-known project with the same name.)
- CSV `tags` are `;`-separated. Unknown tags or more than 4 make the row invalid. An empty `port` means the protocol default. The header must match the column list exactly; headers are case-insensitive.
- The **name** cap is 60 characters; the spec has none. Other caps: ssh_user 32 (`[A-Za-z0-9._-]`), URLs 300, slug base 48.
- `access` for MUDs and BBSes with in-game or in-BBS signup is `open`. `registration` means signing up out of band (e.g. SDF, tilde.town).
- If DNS lookup fails during import, the row is **invalid** (reason given), not **blocked**. `blocked` is reserved for policy refusals.
- Re-import re-verifies the *most recent* rejected imported row for the endpoint, without updating its fields from the CSV. A rejected user submission is left alone and a new row is created alongside it.
- `import` requires an existing, fully migrated DB and won't migrate for you. `serve` migrates automatically on start.
- `admin promote` is not implemented. `TTYD_ADMIN_GITHUB_IDS` is the single source of admin truth (applied at login in M7).
- Slugs: transliterated to ASCII, apostrophes dropped, other non-alphanumerics become `-`. If nothing usable remains, the host is used, then `app`.
- sqlx runtime-checked `query_as` + `FromRow`, not compile-time macros. The macros need a live DB or a committed `.sqlx` cache at build time, which complicates Windows dev and Docker builds. Covered by integration tests against a real SQLite file.
- `net_guard` blocks a few ranges **beyond** §7.2, all special-purpose: 192.0.0.0/24, 192.88.99.0/24, 0.0.0.0/8 (all of it), 64:ff9b:1::/48 (local-use NAT64), fec0::/10, 100::/64, 2001:2::/48, 3fff::/20, and anything outside IPv6 global unicast 2000::/3. It also blocks the `.home.arpa` hostname suffix.
- The DNS resolver uses the system configuration. Names are queried fully qualified (trailing dot), so search domains are never appended.
- User-facing DNS errors are plain words ("the name doesn't exist" / "the DNS lookup failed"). Details go to the debug log.
- The session key is given as 128 hex characters. In dev it's random per process, so sessions don't survive a restart.

## Crates added

| Crate | Why |
|---|---|
| `tokio` | Async runtime required by the spec (§3.1). |
| `clap` (derive) | CLI subcommands; the standard choice. |
| `sqlx` (sqlite, migrate, macros) | SQLite pool + migrations per §3.2; bundles SQLite, so no system dependency. |
| `serde` | Deserializing CSV rows (and later JSON). |
| `csv` | Robust CSV parsing (quoting, trimming) for the importer. |
| `anyhow` | Error context in the binary and top-level flows. |
| `thiserror` | Typed errors for domain and `net_guard`. |
| `tracing`, `tracing-subscriber` (env-filter, json) | Logging per §3.2 / §18. |
| `hickory-resolver` | DNS A/AAAA (and TXT later) per §3.2 and §7. |
| `idna` | IDN → punycode host normalization (D17); already a dependency of `url`. |
| `url` | Strict http/https URL validation for homepage/source fields. |
| `unicode-normalization` | NFC at write time (§14.1) and NFD for ASCII transliteration. |
| `getrandom` | CSPRNG for the dev session key (and claim tokens in M8). |
| `proptest` (dev) | Property tests required for `sanitize` (§14.1). |
| `tempfile` (dev) | Throwaway SQLite files in integration tests. |
| `axum` | The web framework the spec names (§3.2). |
| `maud` (axum feature) | Compile-time templates that escape by default (chosen in M2 planning). |
| `tower-http` (compression-gzip, set-header, timeout) | Gzip (assumed by the §12.10 budget) and security headers on every response; `timeout` (M9) caps request time at 30 s. |
| `tower` (dev, util) | `oneshot` for in-process route tests. |
| `http-body-util` (dev) | Reading response bodies in route tests. |

| `rustls` (ring, tls12; no default features) | TLS for telnet+tls probes (§3.2). The ring backend avoids aws-lc-rs's CMake/NASM build requirement. |
| `tokio-rustls` (ring) | Async TLS over the guarded `TcpStream` (§3.2). |
| `webpki-roots` | Mozilla root certificates for validating (and noting) probe certificates; no OS store dependency. |
| `serde_json` | `/api/status.json` (and its route test). |
| `rcgen` (dev) | Self-signed certificates for the fake TLS server in probe tests. |
| `insta` (dev) | Committed snapshot tests for the SVG charts (M5 acceptance). |
| `quick-xml` (dev) | Parses the Atom feed in tests to prove it's well-formed XML. |
| `hyper` client + `http1` features (already in the build via axum) | The HTTP/1.1 client under `Guard::fetch_https` (D33): requests over a connection `net_guard` opened, so no library resolves or connects on its own. |
| `hyper-util` (tokio) | `TokioIo`, which adapts the guarded TLS stream for hyper. Already in the build via axum. |
| `http-body-util` (moved from test-only to a normal dependency) | `Full` request bodies and `Limited` for the 1 MiB response cap. |
| `sha2` 0.11 | SHA-256 of session tokens (only hashes are stored). Already in the build via sqlx. |
| `hmac` 0.13 | `HMAC(daily salt, ip)` for rate-limit keys, so raw IPs are never kept (§15). Already in the build. |
| `russh` 0.65 (`ring` only; default features off) | The SSH server the spec names (§3.2). Leaving defaults off means no aws-lc-rs (CMake/NASM on Windows), no zlib, and no `rsa` crate, which has an open timing-attack advisory and isn't needed with an Ed25519 host key. Its client half is used in tests. |

| `encoding_rs` 0.8 | 0.3.4: decodes greetings in GBK/GB18030, Big5, EUC-KR and Windows-1252 (D51). Mozilla's implementation of the WHATWG Encoding Standard (Firefox uses it); no dependencies of note. |
| `flate2` 1.1 | 0.3.2: gzips the cached logged-out directory pages once instead of per request. Already in the build (tower-http's compression uses it). |
| `zstd` 0.14 (default features off) | 0.3.0: compresses stored greeting versions (D47), about 2–4× smaller than raw ANSI. The standard binding to the reference C library, widely used. |

M9 added no crates (one feature flag on `tower-http`, above). Deploy-only, not in Cargo: Litestream 0.3.13 and Caddy 2.8.4 (images or packages), rclone. Dev-only: Docker for the image smoke test, Lighthouse 12 via `npx` (downloaded on first run).

M8 added no crates: TXT lookups use `hickory-resolver`, the SSH banner check uses russh's client half, and tokens use `getrandom`, all already in the build.

Dev tools outside Cargo (not shipped): **Node ≥ 18** runs the parity test and `scripts/browser_check.mjs`; **fonttools + brotli** (Python, in a throwaway venv) were used once to subset the fonts and back `scripts/check_fonts.py`.

## Known gaps / stubs

- **The deploy itself is untested on a real VPS.** The Docker image, the container smoke test, Litestream replication and restore were run here (Docker Desktop on Windows, SeaweedFS standing in for S3). Not run: Caddy with real certificates, the sshd move, the systemd units, the backup timer with rclone, reverse DNS. That's the M9 acceptance "a fresh VPS deploy following only the README works", and it's yours.
- **Docker and IPv6 client addresses:** published ports keep client IPv4 addresses; IPv6 clients may all appear as one address (one rate-limit bucket, one terminal session limit). The systemd install doesn't have this.
- **Render time on the VPS** (§12.10: p95 ≤ 20 ms) is measured locally only (p95 9.2 ms); the README has the command for the server.
- **Seed size for v1 (§23: ≥ 100 live listings)** is M9.5, after M9.
- **The terminal has no command to go back to the welcome screen** (the spec lists none). Numbers from the last numbered view keep working after a details view.
- **Claim methods are verified against fakes only.** Real DNS, a real `.well-known` file, a real MSSP server and a real SSH banner need a domain and servers you control. The DNS method can be tested for real once `tty.directory` (or any domain) is available.
- **`ssh-banner` can't read banners from servers that offer only `ssh-rsa` host keys** (no RSA in our russh build, D34). They get a plain note pointing to DNS, HTTPS or the identification line.
- **Transfers are settled once a minute,** so one can complete up to a minute after its 72 hours.
- **No notification when a transfer starts** (no email): the current owner sees it on `/me` only.
- **`users.avatar_url` stays in the schema but is never filled** (D33).
- **Per-app Open Graph images** are out of scope (D29).
- **IndexNow is tested against a local fake only.** The real `api.indexnow.org` needs the production domain and key (launch checklist).
- **Uptime bars are not keyboard-focusable; per-day details are mouse-only** (hover tooltips). Screen readers get the same values from a hidden table, but sighted keyboard users can't see per-day figures.
- **Screenshots** in `./screenshots/` (git-ignored): `1280-light.png`, `1280-dark.png`, `375-light.png` (release build, Plex), plus the earlier typeface comparison in `screenshots/fonts/`.
- Seed hosts were confirmed by the M3 real run: all 10 answer on their listed ports.
- **No `telnet+tls` app in the seed.** I don't know of one with enough confidence. Please add a known one if you have it.
- **"Back up", Busiest now and the other right-now sections (D22) aren't shown yet.** `status_transitions` is now written on every status change; the derived sections arrive with the terminal (M6) and discovery (M5) work.
- **"up right now" counts status `up` only** (not `degraded`), per your wording.
- **Without probes on, a fresh import never goes live:** in dev, set `TTYD_PROBES=on` to see real data, or use `TTYD_DEV_FAKE_DATA`.
- **Reverse DNS for the probe IP** is a deploy step (README); the probe also identifies itself via its SSH identification string.
