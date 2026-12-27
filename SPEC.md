# tty.directory — Product & Technical Specification

> Source of truth for building tty.directory. Read this file in full before starting any milestone.
> If something here is ambiguous, choose the simplest option consistent with the **Principles** (§1.4), note it in `PROGRESS.md`, and continue. If something here seems wrong, say so before building around it. Decisions in §22 are settled; don't revisit them unless you've found a concrete problem.

---

## 1. Product

### 1.1 Problem
Hundreds of live apps you can reach with a plain `ssh` or `telnet` exist: MUDs, BBSes, SSH games, chats and tools, public-access Unix systems. They're scattered across old directories, awesome-lists and forum posts. Most of those lists are stale, none covers every kind, and none says whether an app is up right now or whether anyone is in it.

### 1.2 Solution
**tty.directory**: the always-up-to-date directory of every live app you can ssh or telnet into. Every listing is health-checked continuously, MUDs report live player counts via MSSP, and the whole directory is browsable from the web, from `ssh tty.directory` and from `telnet tty.directory`.

### 1.3 Inclusion rule
An app belongs here if it is:
1. reachable with a stock `ssh` or `telnet` client (telnet over TLS counts), **and**
2. live: connecting gives you something live to experience in the terminal, **interactive or streaming** (e.g. `telnet towel.blinkenlights.nl`).

Excluded: endpoints that only print static text and disconnect.

Shared or multi-user is **not** required (D32). Whether an app is multi-user is recorded per app (`apps.multi_user`, §4) and can be filtered on ("Multi-user only").

Included: MUDs/MUSHes/MOOs/MUCKs, BBSes (telnet or SSH), apps of any kind over ssh, telnet or raw TCP (chat, games, shared canvases, single-user games and tools; D38), pubnixes/tilde servers. Not included: anything that needs a web browser or `curl`.
Also excluded: terminal *clients* for other protocols (IRC, Gemini, …), private servers.

**Tagline** (web header, terminal welcome, Open Graph image, feed, `/about`): "Every live app you can ssh or telnet into."

### 1.4 Principles (use these to break ties)
1. **Live truth over completeness.** Showing what is actually up beats listing everything.
2. **Content is the design.** No decoration that doesn't carry information.
3. **Fast everywhere.** Server-rendered, tiny payloads, instant interactions.
4. **Safe by construction.** All outbound connections and all untrusted text go through one guarded path each.
5. **Simple beats clever.** One binary, one SQLite file, few dependencies.
6. **Polite crawler.** We are guests on other people's servers.

### 1.5 Users
- **Bored developers:** someone with five idle minutes who runs `ssh tty.directory` to see what's happening right now and jump into something. This is the primary use case for the terminal interface and a major one for the web.
- **Explorers:** curious terminal people looking for something to connect to now.
- **Operators:** people running an app who want it found and described correctly.
- **Admin:** me. One person with limited time, so admin work must be minimal.

---

## 2. Scope

### 2.1 In scope for v1
- Public list of live apps: status, players online (from MSSP, when reported), 30-day uptime, likes, connect command
- **Start here:** an admin-curated row of 5–8 apps for newcomers
- **New this week** plus an Atom feed of new listings
- Expandable rows with details and small charts; shareable page per app (`/a/<slug>`)
- Search; filters (kind, protocol, access, status, multi-user only); sorts (players online, popular, newest, uptime)
- Sign in with GitHub. Logged-in users can **submit** and **like**.
- Automatic verification before a listing goes live; continuous probes after
- **Ownership claims** via token; verified owners can edit their listing
- MSSP probing
- Seed importer (CLI)
- Minimal admin tools
- Read-only `ssh tty.directory` and `telnet tty.directory`
- Privacy essentials (GDPR)

### 2.2 Non-goals for v1
Don't build these, and don't design anything in a way that makes them hard later:
- Comments or reviews
- Login, likes or submissions from SSH (later: identify users by matching their SSH key against `https://github.com/<login>.keys`)
- Proxying or relaying sessions to listed apps. **We only show commands; we never carry user traffic.**
- Ads, sponsorships, payments
- Email notifications
- TUI libraries, chart libraries, frontend frameworks, CSS frameworks

---

## 3. Architecture

### 3.1 Shape
**One Rust binary** on one VPS. Async with `tokio`. All components run as tasks in one process and share one SQLite pool:

| Task | Responsibility |
|---|---|
| `web` | HTTP server: pages, fragments, auth, forms, static assets |
| `ssh` | Read-only SSH directory interface |
| `telnet` | Read-only telnet directory interface |
| `scheduler` | Schedules probes, aggregation, retention, state transitions |
| `probe` workers | Liveness, MSSP, claim verification (bounded concurrency) |

CLI subcommands on the same binary: `serve` (default), `import <file>`, `migrate`, `feature <slug> <rank|none> [--note "<≤ 32 chars>"]` (sets/clears "Start here" and its note, audit-logged; without `--note` the current note is kept, `--note ""` clears it, `none` clears both), `mssp <host> <port> [--tls]` (one MSSP probe, for vetting), `admin promote <github_login>` (optional convenience).

### 3.2 Stack
- Web: `axum`, server-rendered templates (`maud` **or** `askama`: choose one in milestone 1 and record why in `PROGRESS.md`)
- DB: SQLite via `sqlx` (compile-time checked queries if practical), migrations in `migrations/`, WAL mode, `foreign_keys=ON`
- Auth: GitHub OAuth 2.0 (authorization code flow, `state` parameter), hand-rolled over the `net_guard` HTTPS client (D33); server-side sessions in SQLite (the cookie carries a random token; the DB stores its SHA-256), so logout, bans and account deletion take effect immediately
- SSH server: `russh`
- TLS client (for `telnet+tls` probes and HTTPS fetches): `rustls` via `tokio-rustls`. HTTPS requests use `hyper`'s HTTP/1.1 client over a `net_guard` connection (pinned to the validated IP, SNI = hostname, strict certificate validation); no `reqwest`, which would resolve and connect on its own (D33)
- DNS: `hickory-resolver` (needed for TXT lookups and controlled A/AAAA resolution)
- Logging: `tracing` + `tracing-subscriber` (JSON in production, pretty in dev)
- Every additional crate must be justified in one line in `PROGRESS.md`

### 3.3 Repository layout (adjust only with a reason)
```
Cargo.toml
SPEC.md  CLAUDE.md  PROGRESS.md  README.md
migrations/
static/              # css, js, fonts, favicon
templates/           # if askama
seed/sample.csv
src/
  main.rs            # CLI parsing, task spawning
  config.rs
  db/                # models, queries
  domain/            # App, states, kinds, pure logic (uptime math, ranking)
  net_guard.rs       # SSRF protection; the ONLY way to open outbound connections
  sanitize.rs        # the ONLY way to turn untrusted text into displayable text
  probe/
    mod.rs  liveness.rs  telnet_proto.rs  mssp.rs  ssh_banner.rs
  scheduler.rs
  web/
    mod.rs  routes.rs  auth.rs  csrf.rs  rate_limit.rs  chart.rs  feed.rs
    pages/           # one module per page
  submit.rs
  claim.rs
  admin.rs
  term/
    render.rs        # protocol-agnostic text rendering
    session.rs       # line-based command loop shared by ssh + telnet
    ssh.rs  telnet.rs
  import.rs
tests/               # integration tests
build.rs             # embeds the git commit for `ttyd --version`
deploy/              # systemd units, Caddy, Litestream, Compose, update.sh and its tests
.github/workflows/   # CI and releases (D43)
```

### 3.4 Configuration (environment variables)
All have safe dev defaults except secrets. Fail fast at startup if a required secret is missing in production mode.

| Var | Default (dev) | Notes |
|---|---|---|
| `TTYD_ENV` | `dev` | `dev` \| `prod` |
| `TTYD_BASE_URL` | `http://localhost:8080` | used for OAuth redirects, feeds, OG tags |
| `TTYD_HTTP_ADDR` | `127.0.0.1:8080` | behind a reverse proxy in prod |
| `TTYD_SSH_ADDR` | `0.0.0.0:2222` | `0.0.0.0:22` in prod |
| `TTYD_TELNET_ADDR` | `0.0.0.0:2323` | `0.0.0.0:23` in prod |
| `TTYD_DB_PATH` | `./data/ttyd.sqlite` | |
| `TTYD_SSH_HOST_KEY` | `./data/ssh_host_ed25519` | generated on first run if missing |
| `TTYD_SESSION_KEY` | generated in dev | 64-byte key, required in prod |
| `TTYD_GITHUB_CLIENT_ID` / `_SECRET` | — | required for login |
| `TTYD_ADMIN_GITHUB_IDS` | — | comma-separated numeric GitHub IDs |
| `TTYD_PROBES` | `off` in dev, `on` in prod | `on` \| `off`: run the scheduler and probes. Must be off with `TTYD_DEV_FAKE_DATA`; tests never probe |
| `TTYD_PROBE_INTERVAL_SECS` | `300` | liveness |
| `TTYD_META_INTERVAL_SECS` | `1800` | MSSP |
| `TTYD_PROBE_CONCURRENCY` | `16` | |
| `TTYD_MIN_ACCOUNT_AGE_DAYS` | `30` | GitHub account age to submit/like |
| `TTYD_CRAWLER_CONTACT_URL` | `${BASE_URL}/about/crawler` | |
| `TTYD_ADMIN_CONTACT` | — | email address or http(s) URL for reaching the admin (shown on `/about/crawler`, later `/privacy`); **required in prod** |
| `TTYD_TRUSTED_PROXIES` | — | comma-separated IPs; `X-Forwarded-For` is honored only when the peer is one of these (D19) |
| `TTYD_SELF_IPS` | — | comma-separated public IPs of our own server; `net_guard` blocks them (§7) |
| `TTYD_LIMIT_SUBMISSIONS_PER_DAY` | `5` | submissions per user per 24h (§8) |
| `TTYD_LIMIT_VERIFYING` | `3` | apps per user in `verifying` at once (§8) |
| `TTYD_LIMIT_SUBMIT_PER_HOUR` / `_LIKE_PER_HOUR` / `_LOGIN_PER_HOUR` | `10` / `60` / `20` | per-IP token buckets (§8, §14.3) |
| `TTYD_INDEXNOW_KEY` | — | IndexNow key (D40): 8–128 of `[A-Za-z0-9-]`, served at `/<key>.txt`. Pings are sent only with `TTYD_ENV=prod` and an https, non-localhost `TTYD_BASE_URL` |

---

## 4. Data model

Starting point; refine in migrations as needed. All timestamps are UTC, stored as INTEGER unix seconds.

```sql
users(
  id INTEGER PK, github_id INTEGER UNIQUE NOT NULL, github_login TEXT NOT NULL,
  avatar_url TEXT, github_created_at INTEGER NOT NULL,
  is_admin INTEGER NOT NULL DEFAULT 0, is_banned INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL, last_login_at INTEGER
)

apps(
  id INTEGER PK, slug TEXT UNIQUE NOT NULL,
  name TEXT NOT NULL, tagline TEXT,             -- tagline ≤ 80 chars, one line
  description TEXT,                             -- ≤ 1000 chars, plain text, paragraphs by blank line
  kind TEXT NOT NULL,                           -- mud | bbs | app | pubnix | other  (app was ssh-app before M9.6, D38)
  access TEXT NOT NULL,                         -- open | guest | registration
  protocol TEXT NOT NULL,                       -- ssh | telnet | telnet+tls | tcp  (tcp: raw TCP, `nc`, D38)
  host TEXT NOT NULL, port INTEGER NOT NULL,     -- host stored normalized: lowercase, no trailing dot, IDN as punycode (D17)
  ssh_user TEXT,                                -- optional, e.g. "guest" or "new"
  homepage_url TEXT, source_url TEXT,
  terminal_notes TEXT,                          -- ≤ 120 chars: "CP437, 80x25", "UTF-8, 256 colors"
  uses_key_identity INTEGER NOT NULL DEFAULT 0, -- SSH app relies on pubkey as identity
  multi_user INTEGER NOT NULL,                  -- 1 = shared live with other users (D32); 1 for mud,
                                                -- bbs, pubnix by default; an explicit choice for
                                                -- app and other (raw TCP defaults to no, D38)
  state TEXT NOT NULL,                          -- see §5
  state_reason TEXT,                            -- human-readable reason for rejected/hidden
  featured_rank INTEGER,                        -- non-null = in "Start here", ordered asc
  featured_note TEXT,                           -- Start here note (D31), sanitized, ≤ 32 chars
  imported INTEGER NOT NULL DEFAULT 0,          -- seeded via importer
  probe_opt_out INTEGER NOT NULL DEFAULT 0,     -- owner disables MSSP (liveness stays)
  dormant_by_owner INTEGER NOT NULL DEFAULT 0,  -- dormant set by the owner/admin: not revived by a check (D34)
  submitted_by INTEGER REFERENCES users(id),
  owner_id INTEGER REFERENCES users(id), owner_verified_at INTEGER, owner_method TEXT,
  created_at INTEGER NOT NULL, live_at INTEGER, updated_at INTEGER NOT NULL
)
UNIQUE INDEX ON apps(protocol, host, port) WHERE state <> 'rejected'   -- rejected rows never block (D15)

app_tags(app_id, tag)                           -- tag from a curated list in code

likes(user_id, app_id, created_at, PRIMARY KEY(user_id, app_id))

checks(id PK, app_id, checked_at, ok INTEGER, latency_ms INTEGER, error_kind TEXT)
  -- error_kind: timeout | refused | dns | unreachable | tls | bad_banner | blocked_address | other
  -- retention: 7 days

daily_uptime(app_id, day TEXT /* YYYY-MM-DD UTC */, checks_total, checks_ok, avg_latency_ms,
  PRIMARY KEY(app_id, day))                     -- retention: forever (0.3.0; was 400 days),
                                                -- deleted only with the listing

players_daily(app_id, day TEXT /* YYYY-MM-DD UTC */, samples, players_sum, players_min,
  players_max, PRIMARY KEY(app_id, day))        -- 0.3.0: from player_samples; forever, deleted
  -- with the listing. Averages over any span are SUM(players_sum) / SUM(samples), never an
  -- average of daily averages.
  -- Both daily tables are rebuilt hourly from the raw rows for yesterday and today, every
  -- complete day in the raw window that has raw rows but no daily rows (gap fill after
  -- downtime), and on the first run after a start every complete day in the window. A day
  -- is complete while all its raw rows still exist (its start ≥ now − 7 days); older days
  -- are never rebuilt, and a rebuild never lowers a stored day's counts.

app_status(app_id PK, status TEXT /* up|degraded|down|unknown */, consecutive_failures,
  last_checked_at, last_ok_at, status_since,
  tls_note TEXT /* telnet+tls only: null | untrusted (incl. self-signed) | expired | name-mismatch | invalid */)

status_transitions(id PK, app_id, from_status TEXT, to_status TEXT, at INTEGER)
  -- one row written whenever app_status.status changes (same transaction); index (app_id, at)
  -- "Back up" (§10) is derived from it: a down→up row in the last 24h whose preceding
  -- transition into down is ≥ 6h earlier; "back after X" = at(down→up) − at(→down)
  -- retention: 1 year (long outages must still be measurable when the app returns)

app_meta(app_id PK, players INTEGER,             -- MSSP only (D23); no source column reported_name TEXT,
  reported_uptime INTEGER, codebase TEXT, genre TEXT, website TEXT, raw_json TEXT, updated_at)

player_samples(app_id, sampled_at, players)    -- retention: 7 days (0.3.0; was 48 hours)

-- Greetings (0.3.0, D46/D47): telnet, telnet+tls and tcp apps only (§6.5)
apps.capture_opt_out, apps.preview_hidden       -- 0/1: owner turned capture off; admin hid it
apps.capture_tried_at                           -- last capture attempt (at most once a day)
app_previews(app_id PK, body TEXT /* cells + colours, ≤ 16 KB */, updated_at)
  -- the latest successful capture: what the site shows
greeting_versions(id PK, app_id, fingerprint BLOB /* SHA-256, 32 bytes */,
  content BLOB /* the screen as ANSI, zstd, ≤ 32 KB */, first_seen, last_seen, times_seen,
  UNIQUE(app_id, fingerprint))                  -- forever; at most 50 per app (the capped
                                                -- archive; the site shows app_previews)

-- What probes see, kept forever (0.3.0, D48); one row per distinct value
mssp_snapshots(id PK, app_id, fingerprint BLOB /* SHA-256 without PLAYERS, UPTIME, *PLAYERS*, *TIME*
  and purely numeric values (0.3.1) */, data TEXT /* the full set as first seen, JSON */, first_seen,
  last_seen, fp_version /* 2 = the 0.3.1 rule */, UNIQUE(app_id, fingerprint))
app_reboots(app_id, booted_at /* MSSP UPTIME */, first_seen, last_seen, PRIMARY KEY(app_id, booted_at))
  -- a boot time within 2 minutes of the latest is the same boot
app_identity(id PK, app_id, kind TEXT /* ssh_host_key | ssh_version | telnet_options */, value TEXT,
  first_seen, last_seen, UNIQUE(app_id, kind, value))
apps.identity_tried_at                          -- last SSH identity read (at most once a day)
apps.charset                                    -- 0.3.4: cp437|latin1|gbk|big5|euc-kr when a directory
                                                -- recorded one (greetings, §6.5); NULL unknown
directory_daily(day PK, listings, up /* live listings, up: today's last hourly snapshot */,
  players_avg REAL /* Σ apps' daily averages */, players_peak /* busiest hour's total */)
listing_changes(id PK, app_id, at, user_id /* SET NULL */, field TEXT /* name|host|port|kind|description */,
  old_value, new_value)                         -- index (app_id, at); admins only

claims(id PK, app_id, user_id, token TEXT UNIQUE, created_at, expires_at,
  verified_at, method TEXT, pending_transfer_until INTEGER)
  -- open: verified_at NULL and expires_at > now; pending transfer: verified_at and
  -- pending_transfer_until set; owner claim: verified_at set, no pending time (D34)

audit_log(id PK, at, actor_user_id, action TEXT, app_id, detail TEXT)
  -- admin actions, ownership changes, bans; retention: 1 year
```

**Field precedence when displaying:** owner-edited value > submitter value > MSSP value > empty. Resolved at display time: `apps` holds only human-entered values (owner edits overwrite submitter values in place), `app_meta` holds only MSSP-reported values, and MSSP data is **never** copied into `apps` (D18).

**Deletes:** rows owned by an app (`app_tags`, `likes`, `checks`, `daily_uptime`, `players_daily`, `app_status`, `app_meta`, `player_samples`, `claims`, `app_previews`, `greeting_versions`, `mssp_snapshots`, `app_reboots`, `app_identity`, `listing_changes`) are `ON DELETE CASCADE` on `app_id`. `likes.user_id` and `claims.user_id` also cascade. `apps.submitted_by`, `apps.owner_id`, `audit_log.actor_user_id`, `audit_log.app_id` and `listing_changes.user_id` are `ON DELETE SET NULL`; code clears `owner_verified_at`/`owner_method` alongside `owner_id`. Audit entries record the slug and login in `detail` so they stay readable.

**Bans** (D20): `users.is_banned` is the only ban state. Visibility is computed, never written into `apps.state`: an app submitted by a banned user and not owned by a different verified owner is treated as hidden. Unbanning restores it with no data change.

**Curated tags** (in code, easy to extend): `chat, game, art, social, roleplay, fantasy, sci-fi, pvp, newbie-friendly, retro, tool, community, other`.

---

## 5. Lifecycle & states

```
           submit / import
                 │
                 ▼
            ┌──────────┐  ≥2/3 checks pass  ┌──────┐
            │verifying │ ─────────────────▶ │ live │◀──────────┐
            └──────────┘                    └──────┘           │ first ok check
                 │ ≥2/3 checks fail           │  down 14 days  │
                 ▼                            ▼ continuously   │
            ┌──────────┐                 ┌─────────┐           │
            │ rejected │                 │ dormant │ ──────────┘
            └──────────┘                 └─────────┘
   admin may set any state → hidden (and back); owner may set live ↔ dormant
```

- `verifying`: 3 liveness checks ~2 minutes apart. At least 2 of 3 pass → `live` (set `live_at`). Otherwise → `rejected` with a plain `state_reason` (from the most recent failure). The decision may be made as soon as it is certain (2 passes, or 2 failures). No other retry logic (D16).
- `rejected`: visible only to the submitter and admin. The submitter can edit and **resubmit**, which goes back to `verifying`. Rejected rows never block dedupe (D15). Re-running the importer re-verifies rejected rows that were imported (§17).
- `live`: shown in listings.
- `dormant`: hidden from the default listing but visible with the "Include dormant" filter; `/a/<slug>` still works with a notice. Returns to `live` automatically on the first successful check, **unless the owner set it dormant** (`apps.dormant_by_owner`, D34): then only the owner or the admin sets it live again. Probes continue at the dormant interval either way.
- `hidden`: admin only. Invisible everywhere except to the admin and owner. `state_reason` is shown to the owner.

Status (separate from state) for `live` apps: `up`; `degraded` after 1 failed check; `down` after 2+ consecutive failures; `unknown` before the first check.

---

## 6. Probes

### 6.1 Scheduling
- One scheduler loop. Each app gets its next run at `interval ± 10% jitter`. Probes run in a bounded worker pool (`TTYD_PROBE_CONCURRENCY`).
- Liveness every `TTYD_PROBE_INTERVAL_SECS` for `verifying`, `live`, `dormant`. Dormant apps are checked every 6 hours instead.
- MSSP every `TTYD_META_INTERVAL_SECS`, only for `live` telnet and telnet+tls apps without `probe_opt_out`. This is the only metadata probe (D23).
- Never more than one connection at a time per (host, port). Never retry within the same interval.
- Hourly: rebuild `daily_uptime` (from `checks`) and `players_daily` (from `player_samples`) as §4 describes, with the players half of `directory_daily` for the same days, then today's `directory_daily` listings snapshot (D48). Daily: apply retention, apply dormant transitions.
- The meta job also runs for live SSH apps (D48): at most once a day, the SSH identity read (§6.6).

### 6.2 Liveness
All connections go through `net_guard` (§7). Overall timeout of 5s per probe.

- **ssh:** connect, read the server identification line (up to 255 bytes, terminated by CRLF), which starts with `SSH-`. Per RFC 4253 §4.2 other lines may precede it; skip them (each ≤ 255 bytes, ≤ 8 KB in total). Only non-SSH lines, an over-long line, or non-SSH text followed by silence is `bad_banner`. Send our own identification line, `SSH-2.0-ttydirectory_probe`, then close. **Never authenticate.**
- **telnet:** connect. Up if any byte arrives within 3s, or if the connection stays open 3s without being closed. Close politely.
- **tcp** (D38): the same as telnet, and **no byte is ever sent** (no IAC, no MSSP; the MSSP probe never connects).
- **telnet+tls:** TLS handshake with SNI = host (certificate validation on; record `tls` errors distinctly; a certificate that fails validation, e.g. self-signed, expired or for another name, is acceptable for liveness but recorded in `app_status.tls_note`; handshake failures are `tls` errors), then the same as telnet.
- Latency = time from connect start to first byte, or to TLS-handshake completion plus first byte.

### 6.3 MSSP (telnet and telnet+tls)
- Use the telnet layer from `probe/telnet_proto.rs` (shared with the `telnet` interface).
- On receiving `IAC WILL MSSP` (option 70), reply `IAC DO MSSP`. Parse `IAC SB MSSP (MSSP_VAR name (MSSP_VAL value)+)+ IAC SE`, where `MSSP_VAR = 1` and `MSSP_VAL = 2`. A variable may have multiple values. Handle `IAC IAC` escaping. Cap the subnegotiation at 16 KB.
- Refuse (`DONT`/`WONT`) every other option except the ones needed to stay polite (it's fine to refuse everything else).
- If no `WILL MSSP` arrives within 4s, skip quietly. If the server sends data first (a login banner), keep reading for the remaining window.
- Store `PLAYERS` (integer), `UPTIME` (unix seconds), `NAME`, `CODEBASE`, `GENRE`, `WEBSITE` in `app_meta`; keep the full set in `raw_json`. Append `PLAYERS` to `player_samples`. Never write these into `apps` (D18).
- All MSSP values are untrusted: sanitize (§14.1) and cap each at 200 chars.
- `PLAYERS` outside 0–100,000 is ignored (not stored, not sampled) and logged as a warning with the app's slug, so one broken or hostile server can't inflate the online total.
- The plain-text `MSSP-REQUEST` login command some MUDs support is not used in v1; such MUDs simply show no player count.
- 0.3.0 (D48): every reading also goes to `mssp_snapshots` (deduplicated on everything but `PLAYERS`, `UPTIME`, any name containing `PLAYERS` or `TIME`, and, since 0.3.1, any variable whose values are only numbers (live world counters such as ROOMS, MOBILES, OBJECTS, AREAS and game clocks changed on nearly every poll in production); a repeat only updates `last_seen`; 0.3.0 rows are merged once on start, keeping the earliest), and a plausible `UPTIME` boot time (2000-01-01 … now + 5 min) to `app_reboots`. Every telnet session of the meta job records the options the server offered (`WILL` or `DO`, by name: GMCP, MSDP, MCCP2, MXP, MSSP, NAWS…, unknown ones as `OPT-<n>`) in `app_identity`. Offers made after an MSSP reply ends the session aren't seen.

### 6.4 Crawler etiquette
- Our probe source IP has reverse DNS `probe.tty.directory` (documented in the README as a deploy step).
- `/about/crawler` explains what we check, how often, from where, and how to opt out (claim the listing and set `probe_opt_out`, or contact the admin). Since 0.3.0 it also describes the greeting capture (§6.5) and how to turn it off.
- The SSH identification string and the HTTP `User-Agent` (`tty.directory-probe/1.0 (+<contact url>)`) both identify us.

### 6.5 Greeting capture (0.3.0, D46/D47)
- **What:** the first screen a `live` telnet, telnet+tls or tcp app sends: whatever arrives in the first 4 s, at most 64 KB, rendered onto an 80×25 screen (`preview.rs`: cursor movement, erase, SGR colours and CP437; every character through `sanitize::screen_char`, §14.1). SSH apps are never captured (that would need authenticating).
- **Character set** (0.3.4): valid UTF-8 is read as UTF-8. Otherwise the server's MSSP `CHARSET` (this probe's, else the last stored), else `apps.charset` (a directory's record; mu*index's for the 0.3.2 seed), else (0.3.6, D56) a **guarded detector**: Mozilla's chardetng limited to GBK, Big5 and EUC-KR, taken only when the bytes decode without an error and at least 80 % of the non-ASCII text comes out as CJK characters or the box drawing those charsets carry; else CP437. What the bytes were read as is stored with the capture (`app_previews.charset`) and shown as the Charset detail. An ideographic space (U+3000) keeps its two columns (stored as two spaces). Supported: GBK (as GB18030), Big5, EUC-KR, Latin-1 (as Windows-1252), CP437. **Wide characters** (Han, Hangul, Kana, fullwidth forms) take two of the 80 columns; on a screen with such characters every other non-ASCII character does too (box drawing is double-byte in GBK, Big5 and EUC-KR, and the screens are laid out that way). The HTML gives each one a two-column box (`.tp .w`), and a horizontal rule in one is drawn twice so it stays a line.
- **How:** on the meta job's connection, at most once a day per app (`apps.capture_tried_at`), whether it succeeds or not. Nothing is sent except the telnet replies MSSP already uses (accept MSSP, refuse every other option); tcp apps get no byte at all (D38). Never credentials, never input, never a second screen. An app without MSSP (or with `probe_opt_out`) is connected to only when a capture is due.
- **Outcomes:** a screen replaces `app_previews` (the latest successful capture, kept apart from the capped archive); an empty capture (nothing visible), a failed one (no connection) and a truncated one (64 KB reached) change nothing, here or in the stored versions.
- **Versions** (`greeting_versions`, D47): every successful capture is stored by fingerprint:
  - **Fingerprint:** SHA-256 over the screen's cells and colours with every number (digits, with `,` `.` `:` between digits) replaced by `#` and runs of spaces collapsed, so player counts, clocks and dates never make a new version.
  - **Match:** a capture with a stored fingerprint updates its `last_seen`, `times_seen` and content (the latest screen with that fingerprint). A new fingerprint is stored at once.
  - **Cap:** at most 50 versions per app. Past the cap, matches still update `last_seen`; new fingerprints are not stored.
  - **Shown:** never listed; the archive isn't read by the site. What a listing shows is always the latest successful capture (`app_previews`), stored or not past the cap. A dormant listing (§5: down for good) shows it captioned "Greeting · last seen 2026-11-13" (§12.6).
  - **Retention:** forever; deleted with the listing, or when the owner turns capture off. An admin hide only hides it from the site.
- **Opt-out and hide:** the owner turns capture off in the owner settings (deletes `app_previews` and every stored version, stops capturing); an admin can hide the greeting from the site, the latest capture and a dormant listing's stored one alike (capture continues, nothing is deleted). Both audited.

### 6.6 SSH identity (0.3.0, D48)
- At most once a day per live SSH app (`apps.identity_tried_at`), on the meta job's slot (one connection per endpoint as always): read the identification line, then run key exchange with the russh client to learn the host key the server proves, then disconnect. **No authentication of any kind**, not even `none`. A server with only `ssh-rsa` keys gives its version line but no key (no RSA in our build).
- Recorded in `app_identity`: `ssh_version` (the line, sanitized) and `ssh_host_key` ("ssh-ed25519 SHA256:…").
- **Host key changed:** when the newest key was first seen in the last 30 days and an earlier key of the same algorithm exists, the listing (expanded row and app page) shows "Host key · Changed 2026-12-20" in the meta list. A server that only adds a key type isn't a change.

---

## 7. Network safety (SSRF): `net_guard.rs`

Every outbound connection (liveness, MSSP, claim checks, GitHub API excepted) **must** go through this module. No other code may call `TcpStream::connect` or construct an HTTP client for user-supplied hosts. Enforce it with a code review checklist item and a test that greps for violations.

1. Resolve the host with `hickory-resolver` (A and AAAA), or parse it as an IP literal.
2. Reject if **any** resolved address is: unspecified, loopback, private (10/8, 172.16/12, 192.168/16), CGNAT (100.64/10), link-local (169.254/16, fe80::/10), multicast, broadcast, documentation (192.0.2/24, 198.51.100/24, 203.0.113/24, 2001:db8::/32), benchmarking (198.18/15), reserved (240/4), unique-local (fc00::/7), IPv4-mapped/compatible IPv6 that maps to any of the above, NAT64 (64:ff9b::/96) to any of the above, 6to4 / Teredo forms that embed blocked IPv4, or our own server's public addresses (`TTYD_SELF_IPS`).
3. Reject the hostnames `localhost`, `*.localhost`, `*.local`, `*.internal`, and single-label names.
4. **Connect to the validated IP directly** (for HTTPS, pin the resolved IP while keeping SNI/Host = hostname). Never re-resolve between validation and connect. Re-validate on every probe (DNS rebinding).
5. Allowed ports: 1–65535 except a small denylist of ports we never probe (25, 465, 587 mail; 135–139, 445 SMB/RPC; 111 portmap; 6379 Redis; 11211 memcached; 5432 Postgres; 3306 MySQL; 9200 Elasticsearch; 2375/2376 Docker).
6. Failures return `error_kind = blocked_address` with a plain message.

---

## 8. Submissions

Any logged-in, non-banned user whose GitHub account is at least `TTYD_MIN_ACCOUNT_AGE_DAYS` old can submit. Submitters don't need to own the app.

**Form fields:** name*, kind*, protocol*, host*, port* (prefilled 22 / 23 / 992 depending on protocol; required for raw TCP, which has no usual port), ssh_user, access*, tagline, description, homepage_url, source_url, tags (up to 4), terminal_notes, uses_key_identity (shown for ssh only), multi_user (D32: "Can several people use it together?"; preset to yes and editable for mud, bbs and pubnix; a required yes/no with nothing preselected for app and other, except raw TCP apps, which default to no). Short help text under each field; no walls of text.

**Pipeline:**
1. **Validate:** lengths, trimmed, sanitized (§14.1); URLs must be `http`/`https` with a host; the host must be a valid hostname or IP literal; port 1–65535.
2. **Dedupe** on (protocol, normalized host, port) (D17). If a non-rejected app exists, show "Already listed" with a link. Rejected rows never block.
3. **Guard:** run `net_guard` validation synchronously so the user gets immediate feedback for blocked addresses.
4. **Create** the app as `verifying`, generate a slug (lowercase ASCII, `-` separators, unique; append `-2`, `-3`…), and enqueue 3 checks ~2 minutes apart. For telnet and telnet+tls apps, run one MSSP probe during verification so `app_meta` is populated when the app goes live (shown via display-time precedence, §4).
5. **Status page** `/submissions/<app_id>`: shows check progress ("2 of 3 checks passed"; 2 needed), errors in plain words, and the final state. Works with plain refresh; JS polls `/submissions/<id>/status` every 5s.
6. On `live`: the app appears in New this week and the Atom feed (unless `imported`).

**Error message examples:** "Couldn't connect to mud.example.com:4000 — the connection timed out." · "That address is a private network address and can't be listed." · "The server answered, but not with an SSH greeting."

**Limits** (all in config, sensible defaults): ≤ 5 submissions per user per 24h; ≤ 3 apps in `verifying` per user; per-IP token buckets for submit (10/h), like (60/h), login (20/h). When a limit is hit, say when they can try again.

**Editing:** the submitter may edit their own listing until it has a verified owner. After that, only the owner (and admin) can edit. Changing host/port/protocol sends the listing back to `verifying`. With a verified owner, ownership follows the proof (D34): before the change is saved, the owner's token is checked on the **new** endpoint with every applicable method; found keeps ownership, not found releases it (`release_endpoint_change` in the audit log). The edit page warns: "Publish your verification on the new address first, or you'll lose verified ownership."

---

## 9. Ownership claims

### 9.1 Flow
1. A logged-in user opens `/a/<slug>/claim`. The site creates (or reuses an unexpired) token bound to **(app, user)**, valid 7 days until verified; a verified owner's token stays valid for as long as they own the app, because transfer protection and endpoint changes re-check it (D34):
   ```
   tty-directory-verify=<32 url-safe random chars from a CSPRNG>
   ```
   Live and dormant apps can be claimed; hidden ones only by those who can see them (owner, submitter, admin); verifying and rejected ones not at all.
2. The page shows the methods available for this app with copy-paste instructions (the full token line for every method), and a **Verify** button.
3. On Verify, the server checks the applicable methods (concurrently) and the first match in the table's order wins. Checks that connect to the listed endpoint share the scheduler's one-connection-per-endpoint rule (§6.1). Rate limit: 10 verify attempts per claim per hour.

### 9.2 Methods (operator-controlled locations only)
| Method | Applies to | Check |
|---|---|---|
| `dns` (recommended) | host is a domain | TXT record at `_tty-directory.<host>` contains the exact token line. Multiple TXT records allowed. |
| `https` | host is a domain | `https://<host>/.well-known/tty-directory.txt` contains the token line. Fetch rules: port 443 only, through `net_guard`, 5s timeout, 16 KB size cap, no redirects except same-host HTTPS ones (max 2). |
| `mssp` | telnet / telnet+tls | MSSP variable `TTY_DIRECTORY_VERIFY` equals the token, either bare or as the full `tty-directory-verify=<token>` line (both exact). |
| `ssh-banner` | ssh | The SSH pre-auth banner (`SSH_MSG_USERAUTH_BANNER`, e.g. OpenSSH `Banner`) contains the token line. The check attempts `none` authentication **only** to receive the banner. It never sends credentials or keys. |
| `ssh-ident` | ssh | The server identification line contains the token as its comment: `SSH-2.0-<software> tty-directory-verify=…`. |

**Not allowed:** tokens found in a telnet/BBS login screen, MOTD or any other in-band text. BBS one-liners, last-callers lists and shout boxes are user-generated, and anyone could plant a token there.

Matching is exact (constant-time compare on the token). Near-misses and tokens issued to another user or another app fail.

### 9.3 Ownership rules
- On success: set `owner_id`, `owner_verified_at`, `owner_method`; write `audit_log`; show "Verified owner" on the listing.
- **Transfer protection:** if the app already has a verified owner and a *different* user's claim succeeds:
  - Re-check the current owner's token with their recorded method. **If it is still published, reject the new claim** ("This listing's current owner's verification is still active").
  - If it is gone, set `pending_transfer_until = now + 72h`, show it on the current owner's `/me` and in `/admin`, and complete the transfer automatically after 72h unless the current owner re-verifies or the admin blocks it.
  - When the 72 hours are over, **both sides are checked again** (D34): the current owner's proof published again cancels the transfer, and so does the claimant's proof being gone. Pressing Verify again while pending keeps the original deadline.
  - Tell owners on the success page: "Keep the record published to keep your listing protected."
- Owners can: edit all fields, set `live ↔ dormant`, set `probe_opt_out`, toggle `uses_key_identity`, delete the listing, and release ownership.
- Ownership follows the proof when the endpoint changes (§8 "Editing", D34).
- `ssh-banner` needs a key exchange the server agrees to; our SSH client has no RSA (§3.2), so a server with only `ssh-rsa` host keys can't use it and is told to use DNS, HTTPS or the identification line.

---

## 10. Curation & discovery

- **Start here:** apps with non-null `featured_rank`, ordered ascending, 5–8 shown. Set by the admin only. Shown above the list on the web and in the terminal. Hidden when empty. Each pick shows a short note (D31): the admin's `featured_note` (≤ 32 chars), else the MSSP genre, else the kind (web only; the terminal leaves the column empty rather than repeat its kind column, §13).
- **New this week:** apps with `live_at` in the last 7 days and `imported = 0`, newest first, max 6 on the web (one compact line of links) and max 3 in the terminal. Hidden when empty.
- **Atom feed** `/feed.atom`: newest 50 non-imported apps by `live_at`.
- **Default sort: players online** (D50, 0.3.4; the website's list and category pages): apps with fresh MSSP players first by players desc, then everything else by likes desc, then name. `?sort=popular` (the Likes header) gives the popular order below. The terminal's list still uses popular.
- **Popular** (D25; the default until 0.3.4): likes desc. Ties are broken by interleaving kinds round-robin in the order mud, app, bbs, pubnix, other; within each kind, apps are ordered by their own signal: players desc for apps with fresh MSSP data, otherwise 30-day uptime desc, then name. Down apps sort below up/degraded ones within every sort.
- **Other sorts** (column headers, §12.5): **popular** (the Likes header, above); **uptime**: 30-day uptime desc, then name; **newest** (`?sort=newest`, no header): `live_at` desc, then name.
- **Popularity:** likes count only from non-banned users whose accounts are old enough to like.
- **Random:** `/random` redirects to, and `r` in the terminal shows, an app chosen **uniformly** among `live` apps with status `up`. Never weighted by players, which would favor MUDs (D23).
- **Player data** comes only from MSSP (D23), so only telnet and telnet+tls apps can have it. SSH apps never show player counts, and the history chart shows uptime only. Every row without a fresh count (SSH apps included) shows a dimmed "–" with the tooltip "This server doesn't report a player count (MSSP)" (D55, 0.3.5; it was empty before). Counts read from login screens or `who` output are not used (D10 stands). **Fresh** means the latest `players` sample is no older than 1 hour.
- **Static player counts** (D52, 0.3.5): a count is static when the app's `player_samples` from the last 48 hours number at least 90, cover at least 47 hours (newest minus oldest) and all hold the same value above 0 (0 is never static: empty MUDs are normal). A static count is still shown, dimmed (`--fg-3`), with the tooltip "This count hasn't changed in 48 hours and may not be live" (the same text for screen readers), on the list, the app page and in `/api/status.json` (`players_static`) and `/listings.json`. It is left out of everything that adds or ranks counts: the header and `/stats` totals, the players sort (it ranks as no players), Busiest now, badges, JSON-LD `players_online`, the app sentence and the directory-wide daily figures (an app static at the end of that day). The terminal list leaves it out of the online column and its app view adds "(unchanged for 48 hours, may not be live)". It recovers with the first sample that differs. The app's own history chart keeps its samples.
- **Right now aggregates** (recomputed every 60s, held in memory; D22):
  - `online_total`: sum of the latest `players` across live apps with fresh MSSP data. Always displayed as a lower bound with a trailing "+" (e.g. "1,284+ people online right now"), because many apps don't report players. `/about` explains: "Counted from MUDs that report players via MSSP."
  - **Headline rule** (D27): show "N+ people online right now" only when **at least 3** live apps have fresh MSSP player data **and** `online_total` ≥ **100**. Otherwise show "{live_count} live apps · {up_count} up right now". Used on the web (§12.4) and the terminal welcome screen (§13).
  - `up_count`: number of apps with state `live` and status `up`.
  - `live_count`: number of apps with state `live` (any status). The same number is used everywhere "live apps" appears (header line, search placeholder, terminal).
  - **Busiest now:** top 5 live apps by `players`, fresh MSSP data only. Omit the section if fewer than 2 apps qualify.
  - **Back up:** apps whose status changed from `down` to `up` in the last 24h after being down at least 6h (derived from `status_transitions`, §4), newest first, max 3. Label: "back after 3 days" / "back after 7 hours".
  - **New this week:** unchanged (non-imported, max 3 in the terminal, 6 on the web).

---

## 11. Connect commands

The command shown and copied must just work. Default forms:
- ssh: `ssh [-p PORT] [user@]host` (omit `-p 22`)
- telnet: `telnet host [port]` (omit port 23)
- tcp (D38): `nc host port`, always with the port (no private form). `/about/connect` notes that Windows has no `nc` by default (Nmap's `ncat` or `telnet` work).
- telnet+tls: not a shell command. Show `host:port` with a `TLS` label and the hint "Use a MUD client with TLS (e.g. Mudlet, TinTin++)". Copying copies `host port`.

**Private connect** (SSH only): a small toggle above the list, "Private connect", stored in the browser's `localStorage` (wrap all access in try/catch; default off). When on, SSH commands become, both as shown in the row and as copied (you never copy something you didn't see),
`ssh -o PubkeyAuthentication=no -o ForwardAgent=no [-p PORT] [user@]host`.
The server renders both forms; the client only switches between them. Without JS the toggle isn't shown.
For apps with `uses_key_identity = 1`, private connect leaves the command unchanged and shows the note "This app uses your SSH key as your identity". A "Why?" link goes to `/about/private-connect`, which explains that SSH servers can see the public keys your client offers and may link them to your identity (e.g. via GitHub's public keys).

---

## 12. Website

### 12.1 Pages
| Route | Purpose |
|---|---|
| `/` | Directory: header, search/filters, Start here, New this week, list |
| `/muds`, `/bbs`, `/apps`, `/pubnix` | Category pages (D40): the directory filtered by kind, with an H1, a plain intro linking to the kind's guide, a count line, its own `<title>`, description and canonical URL, and JSON-LD `CollectionPage`. Take the same filters as `/`. `/?kind=X` alone 301-redirects here; with other filters it renders at `/` with the category page as canonical. `other` has no page |
| `/stats` | Live and up apps per kind, people online (D27 rule), submitted in the last 30 days (imports excluded, D11), last checked (D40) |
| `/guides`, `/guides/<slug>` | Four newcomer guides (D41): `first-mud`, `pubnix`, `bbs`, `ssh-apps`, each ending with "Try one now" |
| `/<key>.txt` | IndexNow key file, only when `TTYD_INDEXNOW_KEY` is set (D40) |
| `/badge/<slug>.svg`, `/badge/<slug>.json` | Status badge (D42): a flat 20 px SVG, or shields.io endpoint JSON. Always 200: `not listed` for unknown and non-public slugs, `try later` over the badge rate limit. `Cache-Control: public, max-age=300` (60 for `try later`) and a strong ETag. Same response for everyone (no session lookup) |
| `/a/<slug>` | App page (same content as an expanded row) with `<title>`, meta description, Open Graph tags, canonical URL. Viewable for `live` and `dormant` apps (dormant with a notice); 404 otherwise until the submitter/owner/admin views (M7/M8) |
| (all pages) | Open Graph + Twitter card tags; one static site-wide image `static/og.png` (1200×630, in the site's style: mono wordmark, header sentence, `ssh tty.directory`), `twitter:card = summary_large_image`. No per-app images in v1 (D29) |
| `/a/<slug>/fragment` | HTML fragment of the expanded content (for inline expand) |
| `/a/<slug>/chart?range=` | The history chart alone (§12.6), `public, max-age=60`; `/a/<slug>?range=` renders the app page with that range (no JS) |
| `/previews.json` | Every shown greeting preview as `{slug: html}` (public listings only), fetched once after load by the list's hover popup (§12.8). `public, max-age=300`; its own rate-limit bucket (§14.3) |
| `/a/<slug>/edit` | Owner/submitter edit form |
| `/a/<slug>/claim` | Claim flow |
| `/submit` | Submission form |
| `/submissions/<id>` (+ `/status`) | Verification progress |
| `/me` | My submissions, owned apps, pending transfers, likes; delete account |
| `/admin` | Admin tools (§16) |
| `/admin/stats` | Admin only (D61): sessions, unique clients and copies per day and month; most copied listings |
| `POST /api/copy/<slug>` | A connect-command copy (D61): same-origin, rate-limited, always 204 |
| `/random` | Redirect to a random up app |
| `/feed.atom` | Feed |
| `/privacy` | What is stored, why, how long (incl. backups), how to delete it (§15) |
| `/sitemap.xml` | Every public listing (live and dormant) with `lastmod`, plus the static pages (D35) |
| `/robots.txt` | Allows every crawler, AI crawlers included (no per-bot blocks); points to the sitemap (D35) |
| `/llms.txt` | Plain-text guide for AI tools: what the site is, the licence, where the export is, how fresh status is (D35) |
| `/listings.json` | One-file export of all public listings under CC BY 4.0, each with `status` and `last_checked_at`; cached and rate-limited (D35) |
| `/about`, `/about/crawler`, `/about/private-connect` | Short, plain pages |
| `/about/connect` | "How to connect" (built in M5 with the other about pages). Short sections: **SSH** (built in on macOS, Windows 10+ and Linux); **telnet** (not installed by default on modern macOS/Windows: how to install it per OS, or use `nc host port` as a fallback); **MUD clients** (needed for TLS ports and better for MUDs in general; name a few cross-platform ones such as Mudlet and TinTin++); a link to `/about/private-connect`. |
| `/login`, `/auth/github/callback`, `/logout` (POST) | Auth |
| `/healthz` | Liveness for my own monitoring |

### 12.2 Design direction (this matters)
**Extremely tight, clean, precise and fast.** It should feel like the best trading interfaces in how responsive and exact they are, but **never** like a generic AI-generated landing page.

**Hard NOs:** neon or glow, gradients, blobs, glassmorphism, cards, boxes or borders around everything, drop shadows, hero sections, marketing copy, illustrations, emoji icons, icon fonts, bouncy or decorative animation, skeleton shimmer.

**Do:**
- **Typography-led.** Hierarchy comes from size, weight and gray tone only.
- **Almost no color.** Status is the only semantic color, and it's always paired with text or shape.
- **Strict grid.** Everything aligns to columns and the spacing scale.
- **Content is the design.** The list starts within the first viewport on every screen size.
- Reference mood: Swiss typography and a well-made timetable, not a crypto landing page.

### 12.3 Design tokens (starting values; refine by eye, keep the system)
```
Font UI:    IBM Plex Sans (OFL; self-hosted variable woff2, weights 400–600, subsets latin + latin-ext,
            all OpenType features kept). No stylistic features; tabular numerals on numeric cells only
            (Plex digits are tabular by default). One token each for the family and its feature
            settings, so the typeface is a one-place swap (D26).
Font mono:  Geist Mono (OFL; variable woff2, weights 400–500; D39, replacing IBM Plex Mono) — hosts, commands and the wordmark only;
            set at 0.92em of the surrounding text (optically matched to the UI font), ligatures off
Type scale: 12 / 13 / 14 / 15 / 16 / 20 / 28 px; body 14px/20px; tight negative tracking (-0.01em to -0.02em) on ≥ 20px
Roles:      wordmark   mono 15px/500 --fg
            header sentence 14px --fg-2 (the online count 500 --fg)
            app name   14px/500 --fg          tagline 14px/400 --fg-2
            online     13px tnum --fg         kind, uptime, likes 13px tnum --fg-2
            column headers 12px/500 --fg-3, +0.01em letter-spacing
            list commands  mono --fg-2
Row height: ~40px in the list (desktop)
Weights:    400, 500, 600 only
Spacing:    4 8 12 16 24 32 48 64
Radius:     4px on inputs and buttons only; 0 elsewhere
Max width:  1120px content; text measure ~65ch

Light                       Dark (prefers-color-scheme: dark)
--bg        #ffffff         #0b0b0c
--fg        #0b0b0c         #ededee
--fg-2      #50535a         #adb0b6   (secondary text, taglines; one step stronger in M9's design tweak: 7.7:1 / 9.05:1)
--fg-3      #8b8f97         #6b6f76   (tertiary, meta labels)
--line      #ececee         #1c1d20   (single hairline, used sparingly)
--hover     #f6f6f7         #141518
--focus     #0b0b0c         #ededee   (2px outline, 2px offset)
--up        #2f7d4f         #5fb37b
--degraded  #a8761c         #d1a24a
--down      #b23b31         #e0685e
--nodata    #d9dadd         #2a2b2f
```
Contrast: all text ≥ 4.5:1 against `--bg` (check `--fg-3` and adjust if needed).

### 12.4 Layout of `/`
1. **Header row:** `tty.directory` wordmark (mono, §12.3), then right-aligned: Random · Submit · Log in (logged in: `@login` linking to `/me`, and Log out). No avatars (D33). Random links to `/random`.
2. One plain line: "Every live app you can ssh or telnet into. **1,284+ people online right now** across 312 live apps.", or, when the headline rule (§10, D27) isn't met, "Every live app you can ssh or telnet into. 312 live apps · 287 up right now." The numbers update via the status refresh (§12.8), and the "+" has a `title` explaining that only apps reporting players are counted. **"Live apps" means every listing in state `live`** (any status); the same number is used in the search placeholder.
3. One quiet line: "Also in your terminal:" `ssh tty.directory` `telnet tty.directory` (mono, click-to-copy with the same behavior as list commands), and right-aligned a quiet link "New here? How to connect" → `/about/connect`. On mobile (< 720 px) it is one line: `ssh tty.directory` with a visible copy button, and "How to connect" on the right; telnet is only explained on `/about/connect`.
4. **Controls** (D24): search input (placeholder "Search 312 apps"); **kind** as plain-text tabs "All · MUD · BBS · Apps · Pubnix" ("SSH" before M9.6, D38) (links, so they work without JS); one quiet **"Filters"** disclosure holding protocol, access, status, **language** (D57: `?language=english`, the MSSP LANGUAGE values live listings report, normalized; shown only when some listing reports one; a value nobody reports is ignored), "Multi-user only" (`?multi=1`, D32: only apps with `multi_user = 1`) and "Include dormant" (with an Apply button without JS); "Private connect" (M5). **Sorting** is done by clicking the Online / Uptime / Likes column headers (§12.5).
The status dots hang in the left margin so the name column, the wordmark and the header sentence share one left edge. The list must start within the first viewport at 375, 768 and 1280 px.
5. **Start here** (if any): a grid of borderless cards in `featured_rank` order: the name (500, `--fg`, wraps rather than truncates) with its note below (`--fg-2`, 13px; D31). 4 columns on desktop (2 rows of 8), 3 at 720–1023px, 2 below 720px with only the first 4 picks and names only (notes left out there so at least 4 list rows stay visible at 375×667). Server-rendered, so no layout shift.
6. **New this week** (if any): a single line "New: name · name · name".
7. **The list.**
8. Footer: one line of small links (About · Crawler · Privacy · Feed · `ssh tty.directory`).

### 12.5 List row: collapsed (default)
One line on desktop, columns aligned across rows:

`● status dot` (hanging in the left margin) · **name** + tagline in `--fg-2` (truncated with a real ellipsis directly after the text) · kind · players as a number only (MSSP apps only; otherwise a dimmed "–" with a tooltip, D55, never "n/a") · `99.4%` uptime (D54): over the last 30 days, or over the days there are when the app is newer (the title then says "Over the last 3 days"); daily figures for past days plus today's raw checks. Under 24 hours of checks, or none, a dimmed "new" with the tooltip "Checked for less than a day"; never empty. The uptime sort ranks "new" after every figure. The same rule in the expanded row and app page ("New · checked for less than a day"), the terminal ("new (<1 day)", or "99.4% (3 days)"), the live refresh, and `null` in `/listings.json` · likes as a number only (no glyph; empty at zero, while the expanded row and app page say "No likes yet"; toggles when logged in from M7) · `connect command` in mono

- A column header row (Name · Kind · Online · Uptime · Likes · Connect). **Online, Uptime and Likes are sort controls**: links (so they work without JS) with `aria-sort` on the active one and a subtle indicator. The list carries ARIA table roles so `aria-sort` is valid. On phones (no column headers) the same sort links sit at the top of the "Filters" panel. On desktop (≥ 1024px) the header row is sticky (`top: 0`, `--bg` background, its one hairline below); nothing else is sticky, and nothing is sticky below 1024px. At 375×667 at least 4 rows must be fully visible on first load.
- **Copy:** on hover-capable devices the command text itself is the copy target; a small text "Copy" appears only on row hover/focus (no bordered button). On touch devices (`hover: none`) a visible copy button stays. Feedback: "Copied" for 1.2s. Without JS the command is plain selectable text.
- Rows separated by whitespace and at most one light `--line` hairline. Hover is a `--hover` background only.
- Clicking the row (outside the like/copy controls) expands it.
- The status dot has an accessible label ("Up", "Degraded", "Down", "Unknown") and a `title` with "checked 2 min ago".

### 12.6 List row: expanded
With JS: expand inline by fetching `/a/<slug>/fragment` on first open (cache it; refresh it when re-opened after > 60s). Multiple rows can be open. URL hash `#<slug>` opens a row on load. Without JS: the row name is a normal link to `/a/<slug>`.

Content, in this order:
1. **Status line:** "Up · 212 online · checked 2 min ago · up for 12 days" (or "Down for 2 h 10 min · last up 2 h 15 min ago"). **All times are relative** (D28); each is a `<time datetime="…Z">` whose `title` is the exact UTC timestamp ("2026-11-22 14:05 UTC"). No client-side time zone conversion.
2. **History chart** (0.3.0, replacing the 30-day strip and the 24-hour sparkline, drawn with their exact elements and classes, in the strip's width, 238 px):
   - **Label:** "Players · 7 days" (MSSP apps) or "Uptime · 7 days", then the range's uptime ("99.4% uptime"; "New · checked for less than a day" under 24 hours of checks or without checks, D54). Hovering the chart shows the bucket under the pointer in its place: "2026-12-20 14:00 UTC · avg 212 players · 100.0% uptime".
   - **Range picker:** 24h · 7d · 30d · 1y · All as plain text links (the kind tabs' style), default 24h. A range is offered only when the data reaches past the next shorter range (7d when there's data older than 24h, 30d older than 7d, 1y older than 30d, All older than a year); a single range shows no picker; a request for a range not offered shows the longest offered one below it. Without JS the links are `/a/<slug>?range=7d` (the app page); with JS they swap the chart in place from `/a/<slug>/chart?range=` (cached per range; the app page's URL follows).
   - **Data:** 24h and 7d from the raw rows (24h: every player sample, uptime per hour; 7d: players and uptime per hour); 30d and 1y per UTC day from `daily_uptime` and `players_daily`; All per day, or per 7-day week ending today when that's over 400 days. Every average is sum / samples over the bucket, never an average of averages.
   - **Players** (MSSP apps only): the sparkline's 1.5px line, 24 px high, the average per bucket (every sample for 24h), broken where there is no data, with the latest value and the range's peak beside it.
   - **Uptime:** the strip's bars, one per bucket (6 px, 2 px apart while up to 60 fit; touching beyond), shaded with the strip's colours. Hourly buckets: ≥ 99.5% `--up`, ≥ 95% the lighter mix, > 0% `--degraded`, 0% `--down`, no checks `--nodata`. Daily and weekly buckets: shaded only below 99%. Each bar has a `<title>`; the hidden table lists every bucket.
   - **Endpoint:** `/a/<slug>/chart?range=`: the chart alone, `Cache-Control: public, max-age=60`, 404 unless the listing is public (checked against the cached listing). One SQL statement per request, every part through an index starting with `app_id` (tested with `EXPLAIN QUERY PLAN`).
3. **Greeting preview** (0.3.0, D46; telnet, telnet+tls and tcp apps with a shown capture, §6.5; presentation 0.3.6, D59): the 80×25 screen in mono with its ANSI colours on a dark terminal panel (`--tp-bg`/`--tp-fg`; in dark mode a step lighter than the page), the only element: no card, border or outer padding; one cell (1ch) of padding inside it; scaled down to fit narrow screens. Line height is Geist Mono's cell (1.3 em, from the font's metrics, rounded down to whole pixels so coloured rows don't seam); box-drawing and block characters are Geist Mono's own (`GeistMonoBox.woff2`, loaded only for them), so lines join row to row; `letter-spacing: 0`. In a wide (CJK) cell a corner keeps its stroke in the middle and its arms run to the cell's edges. One dim caption line below: "Captured 5 h ago", or on a dormant listing "Last seen 2026-11-13" (D47; UTC date in `<time>`). The hover popup shows the screen alone. Always the latest successful capture; nothing when there is none, the owner opted out, or an admin hid it.
4. **Description** (~65ch measure).
5. **Meta** as a two-column key/value list: Website · Source · Access · Terminal · Codebase · Genre · Language · Charset · Colour · Protocols · Online since · Tags · Added · Submitted by (`@login`, no avatar) · "Verified owner" mark, each only when known (D56). SSH apps: "Host key · ED25519 SHA256:…" as `ssh` shows it, with "· changed 2026-12-20" for 30 days after a change (D48, §6.6).
   - **Facts** (D56): what our probe observed beats what the server reports. Charset: what the latest greeting's bytes were read as, else MSSP CHARSET. Protocols (GMCP, MSDP, MCCP, MXP, MSP, MCP, Pueblo, TLS): the telnet options offered in our latest session, MCP and Pueblo from the greeting's text, TLS from the protocol; MSSP flags fill in the rest, each marked "reported by the server" (dotted underline and title). Colour: the greeting's (16 or 256), or more if MSSP ANSI / XTERM 256 COLORS / XTERM TRUE COLORS says so (then marked). Language: MSSP LANGUAGE, normalized. Online since: the year in MSSP CREATED when it's 1978 to this year. Never low-level telnet options (NAWS, TTYPE, EOR, SGA) or world statistics. The terminal app view shows the same lines.
6. **Quiet links:** Permalink · Claim this listing (or Edit, if you're the owner).

### 12.7 Charts (`web/chart.rs`)
- Server-rendered inline SVG. No libraries, no canvas.
- Colors come from CSS custom properties (`fill="var(--up)"` via classes), so the theme switches automatically.
- Each chart has `role="img"` plus an `aria-label` summary, and a visually hidden `<table>` of the values.
- Snapshot-tested.

### 12.8 Interaction
- Keyboard: `/` focuses search; `j`/`k` move the row focus; `Enter`/`o` toggles expand; `c` copies the focused row's command; `Esc` collapses or clears search. Shortcuts are disabled while typing in inputs. `?` shows a small shortcut list.
- Search filters instantly client-side over name, tagline, host, tags and kind, with a `?q=` server fallback. Filters and sort are reflected in the URL query.
- Copy shows "Copied" in place of the "Copy" label for 1.2s (§12.5). No toasts. Kind tabs and sort headers apply instantly client-side and fall back to plain links.
- Status refresh: every 60s, JS fetches `/api/status.json` (`slug → {status, players?, players_static?, uptime30?, uptime_text?, uptime_days?}`, plus top-level `online_total` and `live_count`) and updates text in place. The `players` field is present only for apps with MSSP data (absent: the "–" cell, D55); the uptime fields only with a figure (absent: "new", D54). No layout movement and no reordering while the user is interacting.
- **Greeting popup** (0.3.0, D46): on hover-capable devices only, the list fetches `/previews.json` once after load; from then on, pointing at a row that has a greeting, or giving it keyboard focus, shows its preview block (§12.6 item 3) in a plain popup beside the row: the `?` shortcut list's surface (`--bg`, one 1px `--edge` border, 12/16 padding), fixed, so nothing moves. No delay, no fade, no request on hover. It hides on leaving the list, moving to a row without a greeting, blur, Esc and scroll (a scroll caused by focusing a row moves it along instead). `aria-hidden`: the same screen is in the expanded row and on the app page. Previews are never in the list HTML.
- Motion: ≤ 150ms opacity/height transitions only; respect `prefers-reduced-motion`.

### 12.9 Responsive
- **< 720px:** each row is a compact stack: line 1 status dot · name · players · uptime; line 2 tagline; line 3 command with a large copy button. No horizontal scrolling anywhere. Touch targets ≥ 44px.
- **< 400px (down to 320px):** nothing is clipped by the viewport and no two tap targets overlap. The header drops its "·" separators and the nav wraps below the wordmark when both don't fit; a long login is cut with "…". On the terminal line the command and Copy never wrap, and "How to connect" moves to its own line when it doesn't fit beside them (it stays beside them at 375, so §12.4's 4 rows hold). Below 360px the home page leaves out the terminal line entirely (the footer keeps `ssh tty.directory`); category pages keep it. The browser check covers 320, 340 and 360px, logged in and out.
- **720–1023px:** hide the kind column (show kind in the expanded view), keep everything else.
- **≥ 1024px:** full single-line rows.

### 12.10 Performance budget (verify in milestone 9)
- `/` HTML ≤ 60 KB gzipped at 500 apps, ≤ 80 KB at 1,000 (0.3.2: 68 KB measured with 1,068 real rows, about 64 bytes a row); total JS ≤ 15 KB gzipped (vanilla, one file); CSS ≤ 15 KB gzipped (hand-written, one file).
- Fonts: 2 files preloaded (IBM Plex Sans variable, Geist Mono variable), `font-display: swap`, size-adjusted fallback to avoid layout shift.
- Server render time for `/` ≤ 20 ms p95 on the VPS (cache the rendered list for up to 30s; invalidate on writes). 0.3.2: logged-out `/` and the category pages without a query are also cached as finished HTML and gzip bytes, rebuilt with the listing (2 ms p95 at 1,068 rows, from ~22 ms); logged-in viewers and queries render per request.
- Static assets fingerprinted, `Cache-Control: public, max-age=31536000, immutable`. HTML is `no-cache` with an ETag.
- Lighthouse ≥ 98 for performance, accessibility and best practices; CLS = 0.

### 12.11 Accessibility
Semantic HTML (the list is a `<table>` on desktop or a list with proper roles, your call, justified; built as a plain `<ul>` whose cells read on their own, with the active sort as `aria-current` on its link; ARIA table roles on `main`/`ul`/`li` were invalid and removed in M9). Visible focus. Labels on all controls. Status is never conveyed by color alone. Works with VoiceOver/NVDA basics (tested by reading the accessibility tree at minimum).

---

## 13. Terminal interfaces (`ssh` and `telnet`)

Read-only. Plain ASCII: no colors, no box-drawing characters, no TUI library. `term/render.rs` produces lines for a given width; `term/session.rs` runs the line-based command loop; `ssh.rs` and `telnet.rs` handle transport only.

- **Width:** use the PTY width (SSH `pty-req` / `window-change`; telnet NAWS if the client offers it). Clamp to 60–120 columns, default 80.
- **Welcome screen = "right now" view** (D22). It's designed for the bored-dev impulse: everything above the fold, instant, something new on most visits. Sections come from the §10 right-now aggregates.
  ```
  tty.directory - every live app you can ssh or telnet into
  =========================================================
  539+ people online right now across 16 live apps
  (or "16 live apps . 15 up right now" when the headline rule (§10, D27) isn't met)

  BUSIEST NOW
     1  Threshold RPG                   mud      120 online
     2  Realms of Despair               mud      112 online
     3  Legends of the Jedi             mud       76 online

  BACK UP
     4  Level 29                        bbs      back after 3 days

  NEW THIS WEEK
     5  pixelwar                        ssh-app  added 2 days ago

  START HERE
     6  Aardwolf                        mud      Huge, friendly, good first MUD

  [r]andom  [l]ist  [h]elp  [q]uit >
  ```
  - **Columns:** number (4, right-aligned), name (≤ 30, cut at a word boundary with `...`), kind (7), then what's happening. Player counts are right-aligned within their section. Every line is at most width − 1 characters. From 100 columns, a tagline column is added on the right. At 60 columns, names shrink to fit.
  - **Start here** shows the pick's note (§10, D31) in place of what's happening and the tagline. Notes are at most 32 characters, which is exactly the room left at 80 columns, so they're never cut there (at 60 columns they're cut at a word boundary). With no note and no MSSP genre the column is empty: the kind is already in its own column.
  - **Title:** the first line is underlined with `=` to its full length.
  - Numbering runs continuously across sections, so any number opens that app's details.
  - **An app appears at most once,** in the first section it qualifies for.
  - **Busiest now, New this week and Start here show only apps with status `up` or `degraded`** (D30). Back up is the exception, by definition. Down apps still appear in the list, search results and details.
  - Empty sections are omitted entirely (no "none" placeholders). Busiest now needs at least 2 qualifying apps (§10).
  - **Fit to height:** the welcome screen fits the terminal height (from `pty-req` or NAWS; default 24). Start here shrinks first, then Busiest now, neither below 3. If it still doesn't fit, it scrolls. This means the terminal can show fewer than the web's 5 Start here entries.
  - **Back up label:** "back after 7 hours" under 48 h, "back after 3 days" from 48 h.
  - **`r` (random) is the primary action**: it shows the details of an app chosen uniformly among live `up` apps (§10, D23), never the same app twice in a row when there's more than one. `r` again rolls another. It comes first in the prompt.
  - `l` shows the full paginated list in the §10 default sort, two lines per app: `#  NAME  KIND  PROTO  STATUS  ONLINE`, then the connect command in full on the next line (`CONNECT`). A one-line CONNECT column would cut most commands at 80 columns. ONLINE is blank for apps without MSSP data. Numbers run across pages.
  - Connect commands and links are never cut. A long one runs past the width as one line rather than breaking, so it can still be copied.
  - Search (`s`) uses the web's matching rule, also against an ASCII-folded form of the text, so `s kolmardens` finds "Kolmårdens".
  - telnet: the welcome's title and underline are sent at once; the rest waits up to 200 ms for the client's NAWS window size (immediately on `WONT NAWS`).
  - `new` shows every app in New this week, paginated. The welcome section caps it at 3.
- **Views** (D30): no screen clearing, since that would need ESC sequences. Every view after the welcome starts with a blank line and a title underlined with `=` to its full length, so scrollback reads as clear blocks.
- **Prompts** use the classic hotkey style throughout: `[r]andom  [l]ist  [h]elp  [q]uit > ` on the welcome screen, `[n]ext  [p]rev  [r]andom  [h]elp  [q]uit > ` on paginated views, and the same style in help.
- **Instant render:** the welcome screen is pre-rendered from an in-memory snapshot rebuilt every 30s, per common width (60/80/120, others rendered on demand from the same snapshot). Target: the first byte of the welcome screen ≤ 50 ms after the shell channel opens, with no database query on the connect path.
- **Commands:** `<number>` details · `r` random · `l` full list · `n`/`p` next/previous page · `s <query>` search · `k <kind>` filter by kind · `m` multi-user only on/off (D32; applies to `l`, `s`, `k`, `new` and `r`, shown in list titles as "(multi-user only)"; off by default; the welcome screen is unaffected) · `new` new this week · `h` help · `q` quit.
- **Times** are relative only ("up for 12 days", "checked 2 min ago"; D28).
- **Details view** (D30), in this order:
  1. The name as the underlined title.
  2. The exact connect command on its own line, directly under the title (plain form, never truncated; it may run past the width rather than break).
  3. Status.
  4. A 30-character uptime strip (`#` ≥ 99.5%, `+` partial, `.` down, space = no data) with its legend.
  5. The description, wrapped.
  6. Then tagline, kind and protocol (one line each), access, links and terminal notes.

  The status line separates its parts with commas: "Up, 212 online, checked 2 min ago, up for 12 days".
- **Access labels** (terminal and web, no MUD-specific wording): open = "Open: just connect", guest = "Guest login available", registration = "Account required".
- **Line editing:** the server echoes input (character mode) for both telnet and SSH, with one shared line editor. It handles backspace/DEL, CR/LF/CR NUL, Ctrl-C (clears the line) and Ctrl-D (quits on an empty line), and swallows escape sequences such as arrow keys.
- **Telnet specifics:** handle IAC correctly (`IAC IAC`, refuse unknown options, NAWS when offered). Send `WILL ECHO`, `WILL SUPPRESS-GO-AHEAD` and `DO NAWS`. Use CRLF line endings.
- **SSH specifics:** accept `none`, password and publickey auth for any user and ignore credentials (never log them). OpenSSH tries `none` first, so accepting it means clients never offer their keys. Host key persists on disk. Handle `pty-req`, `shell`, `window-change`; reject `exec`, `subsystem`, port forwarding and agent forwarding.
- **Limits:** 10 concurrent sessions per IP, 500 total; idle timeout 10 min; max input line 256 bytes; max session 2h.

---

## 14. Security & abuse

### 14.1 `sanitize.rs`: one module for all untrusted text
Sources: form input, MSSP, GitHub profile data, CSV imports, captured greetings (0.3.0: every screen character through `screen_char`, which drops controls, bidi and zero-width characters; the stored ANSI is re-emitted from the sanitized cells and parsed again on read).
- For **terminal output**: strip C0 controls except `\n` (converted to CRLF by transport), DEL, C1 controls (U+0080–U+009F), ESC-initiated sequences, bidi controls (U+202A–U+202E, U+2066–U+2069, U+200E/F, U+061C), zero-width characters (U+200B–U+200D, U+2060, U+FEFF), and non-ASCII (transliterate where trivial, otherwise `?`), since the terminal interface is ASCII-only.
- For **HTML**: templates escape everything by default (no raw HTML anywhere). Additionally strip controls, bidi and zero-width characters, and NFC-normalize at write time.
- Enforce field length caps at write time.
- Property tests (`proptest`) for both: output never contains a byte < 0x20 except allowed newlines, never ESC, never C1.

### 14.2 Web
- Sessions: server-side (SQLite; D33), `HttpOnly`, `Secure` (prod), `SameSite=Lax` cookies; rotate the session on login; 30-day expiry.
- CSRF token on every POST, plus an `Origin` header check: a POST whose `Origin` doesn't match `TTYD_BASE_URL` is refused; a missing `Origin` is accepted only with a valid CSRF token.
- OAuth: verify `state`; request no scopes beyond reading the public profile (`read:user` is not needed; use the default no-scope flow); fetch `/user` for id, login and `created_at`. The access token is used once and never stored. No avatars are stored or shown (D33).
- Banned users can log in but can't like, submit or edit; they're told why.
- Headers: strict CSP (`default-src 'self'; img-src 'self'; script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'`), `X-Content-Type-Options: nosniff`, `Referrer-Policy: strict-origin-when-cross-origin`, HSTS in prod.
- No inline scripts or styles (CSP compliance).

### 14.3 Rate limits
In-memory token buckets keyed by user id and by IP (hashed). Values in config. Return 429 with a friendly HTML page saying when to retry. Exception: status badges have their own bucket (3600 per IP per hour, a constant) and are never refused with a 429. Over the limit they answer with a gray `try later` badge (200, `max-age=60`), so READMEs never show a broken image (D42). `/previews.json` has its own bucket too (600 per IP per hour, a constant; over it a plain 429 and the list simply shows no popups). The limiter's clock is injected, so tests never depend on wall-clock timing.

Client IP: the TCP peer address, unless the peer is listed in `TTYD_TRUSTED_PROXIES`, in which case use the right-most `X-Forwarded-For` entry that is not itself a trusted proxy. `X-Forwarded-For` from any other peer is ignored (D19).

---

## 15. Privacy (GDPR; the operator is in Sweden)

- Store only what's needed: GitHub id, login and account creation date; likes; submissions; claims. (`users.avatar_url` stays in the schema but is never filled, D33.)
- IP addresses: never stored raw. Rate limiting uses in-memory buckets keyed by `HMAC(daily_rotating_salt, ip)`. There is no per-request access log at all (D36), and Caddy's is off; application logs contain no IPs, tokens or credentials (enforced by a lint test) and are kept at most 14 days by the log driver.
- Backups (D36): no copy is kept longer than 30 days (Litestream 7 days, nightly snapshots 14 locally and 30 days off-site), so a deleted account disappears from every backup within 30 days. `/privacy` says so.
- Only strictly necessary cookies (session, CSRF). Private connect uses `localStorage`, set only by the user. No third-party scripts, analytics services, fonts or CDNs, so no cookie banner is needed.
- **Counting** (0.3.7): page views go to a self-hosted GoatCounter on the same server, reported server-side with no script in any page (D60); sessions to our own ssh/telnet and connect copies are counted in our database as daily totals (D61). `/privacy` says exactly what is counted.
- `/privacy`: a short, plain page covering what is stored, why, how long, and how to delete it.
- `/me` → **Delete account**: deletes the user, their likes and claims; anonymizes `submitted_by` on their submissions (the listings stay); releases ownership of apps they own.
- The probe crawler stores only what operators publish via MSSP and what their servers show anyone who connects: for telnet and tcp apps the first screen (§6.5) and the telnet options offered, for SSH apps the version line and host key (§6.6), documented on `/about/crawler`.
- Retention as `/privacy` states it (0.3.0): individual checks and player counts 7 days; daily uptime and daily player figures, and the stored greetings (up to 50 per app), as long as the listing exists (the greetings also until the owner turns capture off); what a server publishes or shows anyone (MSSP sets and boot times, SSH version and host key fingerprint, telnet options) and the listing change log (with the editor's login, admins only; the login goes with the account), as long as the listing exists; admin and ownership records 1 year. A test holds the page to the constants in code.

---

## 16. Admin (`/admin`, admins only)

Kept deliberately small:
- Recent submissions (last 50) with state and check results
- App actions: hide/unhide (with reason), delete, set/clear `featured_rank`, edit any field. Unhiding sends the app through verification again (3 checks): hidden apps aren't probed, so their status is stale; `live_at` is kept.
- Greeting (0.3.0): hide or show an app's greeting on the site; the data is kept and capture continues (§6.5)
- Changes (0.3.0, D48): the listing change log, newest first (last 200): when, field, who (`@login`, or "deleted account"), old → new. Only here.
- Pending ownership transfers: block or allow now
- Users: ban/unban (banning hides their non-owned submissions and voids their likes; both are computed from `users.is_banned`, so unban restores everything, D20)
- `audit_log` view (last 200)

---

## 17. Seed importer

`ttyd import <file.csv> [--dry-run]` (CSV only in v1, D21)

- Columns: `name, kind, protocol, host, port, access, homepage_url, ssh_user, tags, multi_user, terminal_notes, source`. `terminal_notes` (M9.5) and `source` (0.3.2) are optional: ten- and eleven-column files still import. `source` names where a row came from (`muindex`, `lociterm`, both as `lociterm;muindex`), is stored as `apps.import_source` and shown only on the admin app page. It carries short facts such as "TLS on port 6788", "Guest login: joshua" or "Adult areas, 18+". `tags` are `;`-separated; empty `port` means the protocol default. `multi_user` is `yes`/`no`; empty means yes for mud, bbs and pubnix, no for raw TCP apps, and is invalid otherwise for app and other (D32, D38). The pre-M9.6 kind name `ssh-app` is still accepted as `app` in CSV files, forms and `?kind=` links.
- Each row goes through validation, dedupe and `net_guard` validation, is created as `verifying` with `imported = 1`, and then follows the normal lifecycle. MSSP data lands in `app_meta` only (D18).
- **Re-import:** if the only matching rows are rejected and one of them was imported, that row goes back to `verifying` (reported as `reverify`) instead of creating a new row. Rejected rows submitted by users are not touched; a new row is created alongside them.
- `--dry-run` reads the DB and resolves DNS but writes nothing.
- **Never import descriptions or taglines from other directories.** Leave them empty for owners or MSSP to fill in.
- Prints a summary: created / reverify / duplicate / invalid / blocked, with reasons.
- `seed/sample.csv` holds the launch seed (M9.5: 110 rows across all kinds, every fact from the operator's site or the server itself, each row probed before it was added).
- `seed/muindex-lociterm.csv` (0.3.2, D49) is generated by `scripts/seed_from_sources.mjs` from mu*index's catalogue dump (CC BY 4.0) and LociTerm's `telnetsupport.json` (permission from its creator), against our own `/listings.json`. Only facts: name, address, TLS, homepage. One address per game (plain telnet when there is one, a TLS port noted in `terminal_notes`; WebSocket-only left out). Duplicates are merged across both lists and against ours: the same address; the same domain and port with the same name (shared hosting runs different games on one domain); the same name; a hostname-only name matching a real one. Servers whose only name is a hostname or a codebase placeholder ("Mygame", CoffeeMud's "Unnamed_CM_…") are researched by hand (their MSSP, their welcome screen read from the probe host, their website) and included or skipped per `seed/research-hostnames.csv`, which records why. Kind `mud` unless researched; `access` `open` (owners correct it).

---

## 18. Observability

- `tracing` spans per request, session and probe; JSON logs in prod.
- `/healthz` returns 200 with DB connectivity and scheduler heartbeat age. With `TTYD_BACKUP_MAX_AGE_HOURS` (0.3.1) it also reports when the nightly backup job last verified every layer (local snapshot, off-site copy, a Litestream restore from the bucket that is intact and ≤ 1 h behind), and answers 503 once that is older than the setting, so the uptime monitor alerts on a broken backup. `?backup=skip` leaves the backup out; `update.sh` uses it, so a backup problem can't roll back an upgrade.
- Counters logged every 5 min: probes run/ok/failed by error_kind, active SSH/telnet sessions, submissions, 429s. These replace a per-request access log (D36).

---

## 19. Deployment

- **`systemd` is the recommended install** (your choice for launch, 2026-12-07): the unit in `deploy/systemd/` has `CAP_NET_BIND_SERVICE` for ports 22/23, a locked-down sandbox, and `RestartPreventExitStatus=78` (a missing database stops instead of looping). It keeps client IPv6 addresses.
- **Releases (D43):** a tag `v*` builds `ttyd` in GitHub Actions for ARM64 and x86-64 Linux, natively on Ubuntu 22.04 (glibc 2.35, enforced when packaging), and publishes `ttyd-<version>-<arch>-linux.tar.gz` (the binary, `deploy/`, `seed/sample.csv`) with a `.sha256`. CI (fmt, clippy, tests, `update.sh` tests) must pass first. Servers install and upgrade with `deploy/update.sh <version>`. The server needs no Rust toolchain; building from source stays documented.
- **`deploy/update.sh`** verifies the checksum and that the new binary runs before it changes anything. It keeps `ttyd.prev`, installs the binary and unit files, restarts, and waits up to 30 s for `/healthz`. If that fails it restores the previous binary and unit files and, if the release migrated the database, the pre-migration backup (the migrated file is kept aside), and exits non-zero. An optional read-only GitHub token lives in `/etc/ttyd/github-token` (mode 0600, for a private repository).
- `ttyd --version` prints the version and the git commit, embedded by `build.rs`.
- **Docker Compose is a supported alternative.** It uses a multi-stage `Dockerfile` (build with `cargo build --release`, run on `debian:bookworm-slim` (a shell for debugging) as a non-root user (uid/gid 10001)). In Docker the app listens on 2222/2323 and Compose maps host ports 22/23 onto them, so no capability is needed (D36). `deploy/compose.yml` runs ttyd (`restart: on-failure:3`), Caddy and Litestream. No Docker HEALTHCHECK: monitor `/healthz` externally.
- Reverse proxy (Caddy recommended) terminates TLS for HTTPS and proxies to `TTYD_HTTP_ADDR`; its access log is off.
- **Port 22:** the VPS's admin `sshd` must move to another port (e.g. 2200) **before** tty.directory binds 22. The README gives the exact steps and warns about locking yourself out.
- Persistent volume `./data` for SQLite and the SSH host key. The session key comes from the environment.
- **The database is never created implicitly in production** (launch safety, M9.7). `ttyd init` creates and migrates a new database for a first deploy and refuses if one (or a stray `-wal`/`-shm`/`-journal`) exists. With `TTYD_ENV=prod`, `ttyd serve` and `ttyd migrate` require an existing file at `TTYD_DB_PATH`. Otherwise they stop with "database not found at <path>; run \`ttyd init\` for a first deploy" and exit code 78 (`EX_CONFIG`), which the systemd unit doesn't restart on. Dev keeps creating it on demand. At startup, a database with no live apps logs a loud warning on stderr (expected on a first deploy until the imported apps pass their checks; otherwise a wrong path or lost data).
- **Tests and dev tools write only to their own temp dirs or to paths given explicitly**, enforced by `tests/write_lint.rs`. Only the CLI reads the configured database and host-key paths. `ttyd dev-login` requires `TTYD_DB_PATH` to be set. `browser_check.mjs` defaults to a new temp dir, and `make_og_image.mjs` takes its output path as an argument.
- Backups (D36), three layers: **Litestream** continuously replicates SQLite to S3-compatible storage with server-side encryption (7 days); **`ttyd backup <dir> --keep 14`** writes a nightly `VACUUM INTO` snapshot, checked with `PRAGMA integrity_check`; a systemd timer ships the nightly snapshots off-site with rclone and deletes off-site copies older than 30 days. The SSH host key is backed up once, encrypted, with the secrets (a changed key warns every returning user). The restore procedure is documented and was tested as M9 acceptance. Before applying any pending migration to an existing database, `ttyd` writes `backups/pre-migrate-<version>-<time>.sqlite` (same check) and refuses to start if it can't; those snapshots are deleted after 30 days (M9.6).
- Reverse DNS for the probe IP (§6.4). An external uptime monitor watches `/healthz`.
- README covers: local dev, env vars, GitHub OAuth app setup (callback URL), import, deploy (Docker and systemd), backups and restore, the host key, port-22 migration, uptime monitoring, upgrades, logs, a render-time check.

---

## 20. Testing strategy

- **Unit:** `net_guard` (every blocked range, IPv4-mapped/NAT64/6to4 forms, hostname rules, port denylist), `sanitize` (property tests), MSSP parser (multi-VAL, `IAC IAC`, truncated, oversized, garbage), telnet IAC state machine, uptime/status math, ranking, slug generation, token matching, rate limiter.
- **Integration (in-process):** spin up fake servers on localhost in tests (with a test-only `net_guard` allowlist for 127.0.0.1, enabled **only** under `cfg(test)` or a test config flag that cannot be set in prod) for SSH-banner, telnet, MSSP, TLS and slow/hanging servers; verify probe classification.
- **Claims:** each method passes with the right token and fails with near-miss, wrong-user, wrong-app and expired tokens; transfer protection works.
- **Renderer:** golden-text tests at 60, 80 and 120 columns.
- **Web:** route tests for auth gating, CSRF rejection, 429 behavior, edit permissions.
- **Charts:** SVG snapshot tests (`insta`).
- Every milestone ends with `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` passing.

---

## 21. Milestones

Build in order. Each milestone must compile, run, and meet its acceptance criteria before the next starts. Update `PROGRESS.md` at the end of each one.

**M1 — Skeleton & data**
Cargo project, config, CLI subcommands, migrations for §4, models, `sanitize`, the validation half of `net_guard` (resolve, address/hostname/port rules; no connect), importer with `seed/sample.csv`, `PROGRESS.md`.
✅ `ttyd migrate && ttyd import seed/sample.csv --dry-run` prints a correct summary; the real import creates rows; tests pass.

**M2 — Directory page & design system**
`/` with tokens, layout §12.4, collapsed rows §12.5, search/filters/sort (client and server), responsive §12.9, static asset pipeline, fonts. Uses seed data with fake statuses behind a dev flag.
✅ Looks right at 375px, 768px and 1280px in light and dark; no horizontal scroll; keyboard shortcuts work; no JS console errors; page works with JS disabled.

**M3 — Network guard & liveness**
The connect half of `net_guard` (TCP and TLS connect to validated IPs, test-only loopback allowance), scheduler, liveness probes, `app_status`, `status_transitions`, `daily_uptime` aggregation, retention, the verifying→live/rejected and dormant transitions, `/api/status.json` with live refresh.
✅ The guard test suite passes; local fake servers are classified correctly; seeded apps go live with real status.

**M4 — Telnet protocol & MSSP**
Shared telnet layer, MSSP probe, `app_meta`, `player_samples`, players shown in rows, `/about/crawler`.
✅ Real MUDs from the seed report player counts; parser tests pass; politeness limits are enforced (one connection per host:port, intervals).

**M5 — Expanded rows, app pages, discovery**
Fragments, inline expand, `/a/<slug>`, charts, Start here, New this week, `/random`, Atom feed, OG tags, the rest of the `/about/*` pages, the private connect toggle.
✅ Chart snapshots are committed; the feed validates; deep links `/#slug` work; private connect produces the right commands, including the `uses_key_identity` case.

**M6 — Terminal interfaces**
`term/render.rs`, `session.rs`, telnet server, then SSH server, limits §13.
✅ `telnet localhost 2323` and `ssh -p 2222 localhost` both show the directory, navigate, search and quit cleanly; golden tests pass; escape-injection tests pass (malicious names render inert). The welcome screen shows the right-now sections with real data from M3/M4, omits empty sections, and `r` works repeatedly; time from channel open to the first byte is measured and reported (≤ 50 ms locally).

**M6.5 — Single-user apps in scope (D32)**
`apps.multi_user` (migration with kind defaults), CSV column, "Multi-user only" filter on the web (client and server, parity) and `m` in the terminal, a `Users` line (multi-user / single-user) in details only (no list marker), the new tagline everywhere (header, terminal welcome, OG image regenerated, feed, `/about`, meta tags).
✅ Golden files and screenshots updated; the browser check passes; no "multi-user" claims left in user-facing copy except where it describes the `multi_user` flag.

**M7 — Accounts, likes, submissions**
GitHub OAuth, sessions, CSRF, likes, `/submit`, verification pipeline and status page, edit rules, rate limits (incl. IP hashing for buckets, §15), `/me` with account deletion (moved from M9, D33). The `net_guard` HTTPS client (moved from M8; M8's `https` claim method reuses it).
✅ The full submit → verifying → live flow works end to end; rejection reasons are readable; limits trigger correctly; CSRF and auth tests pass.

**M8 — Claims & admin**
Claim flow with all five methods, transfer protection, owner editing and controls, admin page, audit log, bans. The `https` claim method uses the `net_guard` HTTPS client built in M7. The owner edit page shows the same "Show live player counts" hint as `/about/crawler` for telnet apps without MSSP data.
✅ Every method is verified against local fake servers or a mocked resolver; transfer protection tests pass; admin actions are logged.

**M9 — Privacy, hardening, deploy**
`/privacy` (account deletion and IP hashing are built in M7), security headers, CSP, performance budget check, Dockerfile, systemd unit, backups, README. **Findability (D35):** `/sitemap.xml`, `/robots.txt`, `/llms.txt`, `/listings.json`, JSON-LD on app pages, and the CC BY 4.0 licence in the footer, `/about`, `llms.txt`, the export, and as a consent line on the submit and edit forms.
✅ Lighthouse targets met (report the numbers); the CSP produces no violations; a fresh VPS deploy following only the README works. The sitemap and export contain exactly the public listings (same visibility rules as the list, D20); the JSON-LD validates as schema.org and survives hostile names (no `</script>` breakout); every exported or JSON-LD listing has `status` and `last_checked_at`.

**M9.5 — Seed growth** (inserted)
The launch seed: ≥ 100 live listings across all kinds, facts only, every row probed and reviewed before it is added (`ttyd probe-csv`).
✅ All 110 seed rows reach live through normal verification.

**M9.6 — Raw TCP apps and the `app` kind** (inserted, D38)
Protocol `tcp` (`nc host port`, probed like telnet with no byte sent), kind `ssh-app` → `app` with the old name accepted as input, the "Apps" tab, game servers moved to `app`, the `nc` note on `/about/connect`. Migration 0008 rebuilds `apps`, and every migration on an existing database is preceded by a checked pre-migration snapshot (startup aborts if it fails).
✅ The tcp probe sends nothing and is classified like telnet; the migration keeps every row and link; the pre-migration backup is written, checked and required; a tcp app goes live end to end.

**M9.7 — Findability extension and guides** (inserted, D40, D41)
Category pages with in-place tab switching (pushState, Back works), the `?kind=` redirect, the generated first sentence on app pages, `/stats`, IndexNow, the sitemap and `llms.txt` additions, and four newcomer guides with honest "Try one now" lists.
✅ Category pages have their own H1, title and canonical and show only their kind; client and server agree on every URL (parity test); the first sentence is right for every status and kind, with players only when fresh; `/stats` follows D11 and D27; "Try one now" lists only live, up apps; IndexNow sends nothing on its first run and retries failures; Lighthouse and the browser check pass on the new pages.

### Post-v1 backlog (not scheduled; don't build yet)

**Text previews.** Show what an app looks like, as text:
1. **Automatic capture** of a telnet app's first screen during probing: at most 80×24, escape codes stripped, sanitized (§14.1), stored as plain text. The owner can opt out, and the admin can hide it.
2. **Owner-pasted preview:** an 80×24 text preview the owner pastes, for any app (including SSH apps, which can't be captured without authenticating).

Rendered in mono in the expanded row, the app page and the terminal details view. **No image uploads** (D37).

*Status (0.3.0):* item 1 is built for the web (D46, §6.5, §12.6), at 80×25 with colours, plus stored greeting versions that a dormant listing keeps showing (D47). Not built: item 2 (owner paste) and the terminal details view.

**M9.8 — Status badges** (inserted after M9.7, D42; built before launch)
`/badge/<slug>.svg` and `/badge/<slug>.json` (shields.io endpoint format). A "Badge" section with a preview and Markdown/HTML snippets on the app page and the owner's edit page. Badges are mentioned in `/about` and `llms.txt`.
✅ Every status renders correctly, with players only when fresh. Hostile names render inert. Hidden and unknown slugs are indistinguishable. The JSON has the shields shape. The caching headers and ETag/304 work. Over the limit a `try later` badge appears (never a 429). Nothing is logged with an IP. White text has ≥ 4.5:1 contrast on every badge color.

---

## 22. Decisions log (settled)

| # | Decision | Why |
|---|---|---|
| D1 | Rust, single binary, SQLite | One process to deploy and back up; the scale is small |
| D2 | Server-rendered HTML + small vanilla JS | Speed, no build chain, works without JS |
| D3 | Terminal UI is plain ASCII, no TUI library | Simplicity, universal compatibility, a deliberate aesthetic |
| D4 | SSH/telnet interfaces are read-only in v1 | Keeps auth out of the terminal |
| D5 | GitHub-only login | The audience is all on GitHub; no passwords to store |
| D6 | Self-serve submissions, auto-live after 3 checks | Low admin load; curation comes via Start here and admin hide |
| D7 | Claims only via operator-controlled locations (DNS, HTTPS, MSSP var, SSH banner/ident) | In-band login text can be user-generated, so it allows takeover |
| D8 | Transfer is blocked while the old owner's proof is live, otherwise 72h delay | Prevents silent hijacks without admin involvement |
| D9 | Copy the plain command by default; private connect is opt-in | The safe-by-default form breaks key-identity apps |
| D10 | Player counts come only from MSSP | Use an existing standard; never ask operators to implement anything custom |
| D11 | Imported apps excluded from New/feed | Otherwise launch day floods "new" |
| D12 | Never proxy user sessions | Trust, privacy, liability |
| D13 | No third-party assets or analytics (0.3.7: page view totals only from a self-hosted GoatCounter fed server-side, D60) | Privacy, speed, no cookie banner |
| D14 | `net_guard` is split: validation in M1, connect in M3 | The importer must classify blocked rows in M1 |
| D15 | Partial unique index on (protocol, host, port) `WHERE state <> 'rejected'`; rejected rows never block | Keeps dedupe and the DB constraint in agreement; no time-based rule to maintain |
| D16 | Verification passes with ≥ 2 of 3 checks (all submissions); re-import re-verifies rejected imported rows; no other retries | One transient failure shouldn't drop a good app; imports have no submitter to resubmit |
| D17 | Hosts stored normalized: lowercase, trailing dot stripped, IDN → punycode | Dedupe and the unique index compare the same form |
| D18 | Field precedence resolved at display time; probe data never copied into `apps` | Copying would freeze MSSP values |
| D19 | `X-Forwarded-For` honored only from `TTYD_TRUSTED_PROXIES` | Behind a proxy every peer is 127.0.0.1; trusting XFF from anyone allows spoofing |
| D20 | Ban is a user flag; app/like visibility is computed from it | Unban restores cleanly without clobbering admin hides |
| D21 | CSV-only import in v1 | `serde_yaml` is unmaintained; CSV is enough for seeding |
| D22 | The terminal welcome screen is a "right now" view (online total, busiest, back up, new, start here) with random as the primary action | The core terminal use case is a bored developer looking for something happening now; a static list doesn't bring people back |
| D23 | tty.json is removed. Metadata comes only from MSSP; SSH apps never show players; random is uniform among up apps, not weighted by players | Follows from D10. Weighting by players would only ever favor MUDs |
| D24 | Directory controls: kind as text tabs, sorting via column headers, other filters in one "Filters" disclosure; no dropdown row | Fewer controls on screen, typography-led; every control is a link or form field, so it works without JS. "Newest" keeps working via `?sort=newest` but has no header (there is no Added column) |
| D25 | Default sort is popular (likes desc) with ties interleaved by kind (mud, ssh-app, bbs, pubnix, other), each kind ordered by its own signal | Players-first put no SSH app above the fold (SSH apps never have MSSP players). Interleaving keeps the first screen varied while likes are sparse, e.g. at launch when every count is 0 |
| D26 | Typeface: IBM Plex Sans + IBM Plex Mono, replacing Inter + JetBrains Mono | Chosen from a side-by-side comparison (Inter / Geist / Plex) at 1280 and 375 px; one family for UI and mono; OFL; digits tabular by default; 92 KB for both preloaded files |
| D27 | Show the online total only with ≥ 3 reporting apps and ≥ 100 players; otherwise "{live} live apps · {up} up right now" (web and terminal) | One or two MUDs reporting a small number made the site look empty and the "+" misleading; live/up counts are always true |
| D28 | All displayed times are relative ("down for 2 h 10 min", "checked 2 min ago"); the exact UTC time is in a `title` on `<time datetime>`; no client-side time zone conversion; terminal relative only | Relative times read the same everywhere, need no JS, and avoid "which time zone is this?" |
| D29 | One static, site-wide Open Graph image (`static/og.png`); no per-app images in v1 | Shares look intentional with zero runtime cost; per-app images would need server-side rendering |
| D30 | Terminal layout: `=`-underlined titles, a blank line before each view, `[x]` hotkey prompts. The welcome screen fits the terminal height, shows each app once, and shows only up or degraded apps (Back up excepted). Details put the connect command directly under the name | Scrollback reads as clear blocks without ESC sequences. A bored visitor should land on something that answers now. The command is what people came for |
| D31 | "Start here" picks carry a short admin note (`apps.featured_note`, ≤ 32 chars so it always fits the terminal at 80 columns, sanitized, set with `ttyd feature … --note`), shown on the web and the terminal welcome screen. Fallback: MSSP genre, then kind on the web; empty in the terminal, which already shows the kind | "Up for 41 days" says nothing about why an app is a good first stop; a curator's line does. The fallbacks keep the row filled without inventing text |
| D32 | Single-user apps are in scope: the inclusion rule is "reachable with a stock ssh/telnet client, and something live to experience, interactive or streaming"; endpoints that only print static text and disconnect are excluded. `apps.multi_user` records whether an app is shared (default yes for mud, bbs, pubnix; an explicit choice for ssh-app and other; existing rows migrate to yes), with a "Multi-user only" filter (web) and `m` (terminal). Tagline: "Every live app you can ssh or telnet into." `ssh-app` stays the one broad kind for SSH apps; no new kind. Headline, Busiest now and player counts are unchanged | Many of the best SSH apps are single-user (games, tools, demos). "Multi-user" excluded them for no user benefit, while the flag keeps "who else is here" findable |
| D33 | Accounts (M7): HTTPS to GitHub via `hyper` over `net_guard` (no `reqwest`); server-side SQLite sessions; no avatars (`@login` as text; CSP `img-src 'self'`); account deletion built in M7; `Origin` must match when present; banned users can log in but not act; the Like button only in the expanded row and on the app page; per-IP limit buckets reset when the daily salt rotates | One guarded path for every outbound connection; revocable sessions; no third-party requests from visitors' browsers; GDPR deletion ships with accounts, not later |
| D34 | Claims (M8): an owner-set dormant state sticks (`apps.dormant_by_owner`); a verified owner's token never expires while they own the app; a due transfer re-checks both sides; ownership follows the proof on endpoint changes (re-check on the new endpoint, release if absent); `TTY_DIRECTORY_VERIFY` accepts the bare token or the full line; claim checks share the probes' one-connection-per-endpoint rule; only live, dormant and (for those who see them) hidden apps can be claimed; `ssh-banner` without RSA support | Closes the gaps in §5 and §9.3 found while planning M8: a dormant state that flips back, tokens expiring under transfer protection, a transfer completing for a claimant who no longer proves anything, and a "Verified owner" mark carried to a server the owner never proved |
| D35 | Findability for search engines and AI (M9): sitemap (live + dormant, `lastmod`), `robots.txt` allowing all crawlers including AI ones (rate limits, not bot blocks, protect the server), `/llms.txt`, a one-file JSON export of public listings (cached, rate-limited), JSON-LD on app pages as the one exception to "no inline scripts" (`application/ld+json` data blocks only, server-generated, `<` `>` `&` escaped as `\u` sequences). Listing data is licensed **CC BY 4.0**, stated in the footer, `/about`, `llms.txt` and the export; the submit and edit forms say "By submitting, you agree that the listing text is published under CC BY 4.0." (facts such as host, port, status and MSSP data are data; user-written text needs the consent). Every exported and JSON-LD listing carries `status` and `last_checked_at` so answers can say "as of" | People ask AI tools where to find servers; the directory should be a citable, reusable reference. An explicit licence makes reuse clearly allowed, and timestamps keep live status honest when it's quoted later |
| D36 | Deploy and operations (M9): `debian:bookworm-slim` runtime image (a shell for debugging) as uid/gid 10001; Docker maps host 22/23 onto 2222/2323 instead of granting `CAP_NET_BIND_SERVICE` (systemd keeps the capability); no Docker HEALTHCHECK, an external monitor watches `/healthz`; no per-request access log (the §18 counters instead), Caddy's off; exports and JSON-LD carry no user logins, only `verified_owner`; backups in three layers (Litestream continuous to encrypted S3-compatible storage, 7 days; nightly `ttyd backup` snapshots, 14 locally; off-site copies of those, 30 days), so nothing outlives 30 days and deleted accounts leave every backup within that window; the SSH host key is backed up once, encrypted, with the secrets; the restore procedure is tested | A lost database costs everyone's listings, a lost host key costs every user a frightening warning, and a backup that keeps deleted accounts forever breaks the privacy promise. The rest keeps the image debuggable and the logs free of personal data |
| D37 | No image uploads, ever: previews of apps are text only (the post-v1 "Text previews" item: captured or owner-pasted 80×24 plain text) | Moderation (uploaded images need review for abuse and illegal content), security (image parsing and storage is attack surface, and serving user files breaks the `img-src 'self'`-only, no-user-files design) and design (a typography-led text directory; a text preview shows a terminal app as it really is) |
| D38 | Raw TCP apps (M9.6): the scope widens to apps reachable with a stock `ssh`, `telnet` or `nc` client; no HTTP or `curl` endpoints (the directory lists session-based apps only). A new protocol `tcp` (connect command `nc host port`) is probed like telnet but never sends a byte (no IAC, no MSSP); `multi_user` defaults to no for tcp. Kind `ssh-app` becomes `app` (the protocol is its own field) and the web tab "SSH" becomes "Apps"; game servers (NetHack, Crawl, FICS, FIBS, IGS…) move from `other` to `app`, and `other` stays for streams and oddities. The tagline is unchanged | Some live terminal apps speak neither SSH nor telnet; `nc` reaches them with a stock tool. "ssh-app" duplicated the protocol field once more protocols carry apps |
| D39 | Mono typeface: Geist Mono (OFL, self-hosted, subset to the same characters as before with features kept), replacing IBM Plex Mono; IBM Plex Sans stays for UI. Amends D26 | Chosen by you from 1280 light/dark and 375 screenshots against JetBrains Mono and Plex Mono: plainer and lighter on the page, the closest in feel to Plex Sans, and 4 KB smaller than Plex Mono (29 KB). Fallback metrics re-measured; Lighthouse CLS stays 0 |
| D40 | Extends D35 (findability; built in M9.7; the as-built details follow this entry's original text): category pages `/muds`, `/bbs`, `/pubnix`, `/apps` (and `/other` if useful), server-rendered with the same list filtered by kind, each with an H1, a one-paragraph plain intro and a canonical URL, in the sitemap, linked from the kind tabs (tabs become real links; JS still filters in place; `?kind=` keeps working); app pages get a generated first sentence from structured data ("<Name> is a <kind> you can connect to with `<command>`. As of <time UTC> it was <status>[, with N players online].") used as the JSON-LD description when there is no owner description; `/stats` (live apps per kind, people online with the same headline rule, apps added in the last 30 days, last updated), in the sitemap and `llms.txt`; IndexNow pings when an app goes live or changes host or state (key file at `/<key>.txt`, key from env, off unless configured, through `net_guard`'s HTTPS client), with Search Console and Bing Webmaster setup in the README launch checklist. **As built (M9.7):** no `/other` page (`other` stays a query filter); `/?kind=X` alone is a 301 to its page, with other filters it renders with the category canonical; every directory page renders all category headings (one shown) so the tabs switch in place, with pushState and Back; on phones a category page shows only the H1 and its guide link (the intro and count would push the list below 4 rows, §12.4). The first sentence names the kind ("a MUD", "a BBS", "a terminal app", "a pubnix (a public-access Unix system)", "a live terminal experience"), says "up, though its last check failed" for degraded, "down for over 14 days" for dormant and "It hasn't been checked yet." when unchecked, and shows the time as `YYYY-MM-DD HH:MM UTC` in `<time>`; it is always shown under the tagline. Meta and JSON-LD descriptions: the human description (cut near 160 characters) > tagline > the generated sentence. IndexNow diffs the sitemap's URLs and `lastmod` every 5 minutes (new, changed and removed URLs, one batched POST); the first run after a start only records state; 429, 5xx and network failures are retried next run, other rejections are not | Category pages and a factual first sentence give search engines and AI tools stable, citable pages per kind and per app; `/stats` answers "how many" questions directly; IndexNow makes new listings show up in search within hours instead of weeks |
| D41 | Newcomer guides (M9.7): `/guides` plus four short pages (first MUD, pubnix, BBS, SSH apps), our own text approved by you, licensed CC BY 4.0, linked from the category pages and `/about`, with JSON-LD `Article`. Each ends with "Try one now": up to 4 live apps of its kind that are up right now (the SSH guide: ssh only), Start here picks first; if none is up, a link to the category page instead. The SSH guide mentions Private connect | Category pages bring people who don't know what a MUD or pubnix is; a short practical guide gets them connected. A suggestion that turns out to be down would break trust on the first try, so the list is honest by construction |
| D42 | Status badges (M9.8): `/badge/<slug>.svg` (flat, 20 px, "tty.directory" on the left in Geist Mono, the status on the right in Plex Sans, both with system-font fallbacks and laid out from Verdana/Geist widths measured by `scripts/measure_badge_font.mjs`, pinned with `textLength`; no scripts, styles or external references; the name only in the escaped title) and `/badge/<slug>.json` (shields.io endpoint: `schemaVersion` 1, `label`, `message`, `color` as hex without `#`, `cacheSeconds` 300). Messages: `up · N online` (fresh MSSP players, N > 0; never for SSH), `up`, `degraded`, `down`, `dormant`, `not checked yet`, `not listed` (unknown, hidden, verifying or rejected: one answer, so non-public listings can't be probed), `try later`. Colors are the site's status hues, darker where needed for ≥ 4.5:1 under white text (degraded `#8a5f12` instead of `#a8761c`). The label is on neutral gray `#3a3b40`: 11.2:1 under white text, 1.69:1 against GitHub dark (`#0d1117`) so it doesn't melt into dark pages, and ≥ 1.5:1 against every status color so the two halves stay separate. A gray light enough for 3:1 against `#0d1117` would match the gray status color. Always 200; `public, max-age=300` (60 for `try later`), strong ETag. Their own rate-limit bucket (3600/IP/hour) with `try later` instead of 429. No session lookup, nothing logged per request (a 5-minute counter only). A "Badge" section with a preview and Markdown/HTML snippets on the app page and the owner's edit page (public listings only). Our pages never load anything from shields.io (D13) | Owners want to show that their server is listed and alive; a badge in a README links back to the directory. Camo and shields.io fetch for many visitors from a few addresses, so the export's 60/hour would break every badge at once; a broken-image badge is worse than a gray one |
| D43 | Release builds in GitHub Actions: CI on every push and PR; a `v*` tag (which must match `Cargo.toml`) builds ARM64 (the Hetzner server) and x86-64 (to be free to switch providers) on native `ubuntu-22.04-arm` / `ubuntu-22.04` runners, and publishes tarballs with checksums. Servers run `deploy/update.sh <version>`, with health check and automatic rollback of the binary, the unit files and, after a migration, the database. No cargo cache in release builds; third-party actions pinned to a commit; only the publish job can write. Both 22.04 runner images are retired on 2027-04-17: move to 24.04 runners (and glibc 2.39) or a 22.04 container before then | A small VPS shouldn't compile Rust, and every install should be the same tested binary. Native runners avoid cross-compiling ring and SQLite and can run the test suite on ARM. sqlx refuses a database with migrations the binary doesn't know, so restoring only the old binary after a migration would leave the site down |
| | *D44–D47 below are the 0.3.0 decisions. The v0.2.0 tag's SPEC used these numbers for styling and history work that was reverted before 0.3.0 and never deployed; those entries no longer apply.* | |
| D44 | History is kept forever (0.3.0): `daily_uptime` is no longer pruned; a new `players_daily` (samples, sum, min, max per UTC day; no peak time) is built from `player_samples`, which with `checks` are kept 7 days. Daily rows are rebuilt only from complete raw days and never shrink; gaps inside the raw window are filled; the migration backfills from the samples there are. Deleted only with the listing (§4) | Long-term uptime and player history is the directory's unique data and costs a few MB a year; 7 days of raw rows give the 7-day chart its hourly detail. Sums, not averages, keep any longer average exact |
| D45 | One history chart with a range picker (24h · 7d · 30d · 1y · All) replaces the 30-day strip and the 24-hour sparkline, drawn with their elements and colours; plain `?range=` links swapped in place with JS from a cacheable one-query endpoint; a range is offered only when it would show more than the next shorter one (§12.6) | Lets people see whether a server is reliably alive over months without adding a chart library, a new visual style, or a slow page |
| D46 | Greeting previews (0.3.0; the backlog's "Text previews" item 1, restored from the reverted work without its page styling): the first screen of telnet, telnet+tls and tcp apps, captured once a day under the probe rules (nothing sent but telnet refusals, first screen only, never credentials), shown 80×25 with colours in the expanded row and app page, and instantly on hover in the list from one prefetched `/previews.json`. Owner opt-out deletes; admin hide hides (§6.5, §12.6, §12.8). Not built: owner paste, terminal view | A greeting shows what a MUD or BBS is like before connecting. Prefetching once keeps hover instant without putting 40 screens in the list HTML; text only, per D37 |
| D47 | Greeting versions (0.3.0, simplified before release at your request): only `greeting_versions`. Every distinct greeting kept forever as zstd-compressed ANSI, keyed by a fingerprint that ignores numbers; a match updates `last_seen`; at most 50 per app (past the cap matches still update, nothing new is stored); failed, empty and truncated captures are ignored. No change log, no debounce, no rotation detection, no public history UI. The site never reads the archive: what a listing shows is always the latest successful capture (`app_previews`), so an app past the cap still shows its newest screen; on a dormant listing it is labelled "last seen <date>". Owner opt-out deletes them, admin hide only hides (§6.5, §12.6). About 1–3 MB a year at 500 apps | When a server goes down for good, its greeting is what's left of what it looked like. One table and one rule are easy to trust; ignoring numbers keeps counters from making versions, and the cap bounds rotating banners without detecting them |
| D48 | Probe history and listing change log (0.3.0): `mssp_snapshots` (the full MSSP set, deduplicated without PLAYERS, UPTIME and names containing PLAYERS or TIME), `app_reboots` (distinct MSSP boot times, 2 minutes' slack), `app_identity` (SSH host key fingerprint and version line from a daily key-exchange-only read; telnet options offered), all one row per distinct value with first and last seen; "Host key · Changed <date>" on SSH listings for 30 days after a same-algorithm key change; `directory_daily` (live listings and up as of the day's last hourly run, players average and busiest hour) from the hourly job; `listing_changes` (name, host, port, kind, description: old, new, when, who), shown only on the admin app page. All forever, deleted with the listing; the editor's login goes with their account. No other new UI. About 4 MB a year at 500 apps (PROGRESS) | What probes see is already in hand and costs almost nothing to keep; it lets later work answer "when did this server change, reboot, or swap its key". A host key change is the one fact worth telling visitors, since their SSH client will warn them. The change log makes edits accountable for admins without publishing who edited what |
| D49 | Seed from mu*index and LociTerm (0.3.2): both creators gave permission; mu*index's catalogue is CC BY 4.0. Everything importable is imported, adult-flagged games included (no adult filter), and verification (3 checks) keeps dead ones out. Duplicates are merged across both lists and against our listings; hostname-only and placeholder names are researched by hand or skipped (`seed/research-hostnames.csv`). Only facts (SPEC §17). `access` is `open` for all (unknown in both sources). Each row's source is stored (`apps.import_source`, admins only). Credit on /about, in /listings.json (`credits`) and llms.txt. The home page budget becomes ≤ 80 KB gzipped at 1,000 apps, and logged-out directory pages are served from a finished-page cache | Both lists are live, measured catalogues of the hobby; one import makes the directory ~10× more complete. Wrong merges and nameless entries would make it worse, so they are checked rather than guessed |
| D50 | The website's default sort is players online (0.3.4, at your request), replacing popular (D25) as the default; popular stays on the Likes header (`?sort=popular`), and the terminal's list keeps popular | After the seed most listings are MUDs reporting players while almost nothing has likes, so popular put arbitrary ties first. D25's worry (no SSH app above the fold) is accepted for now |
| D51 | Greetings in other character sets (0.3.4): decode by the server's MSSP `CHARSET`, then a directory's record (`apps.charset`, mu*index for the seed), then CP437; wide characters take two columns and render in two-column boxes (§6.5) | Seeded Chinese and Korean MUDs (and accented Latin-1 ones) showed garbage. Guessing an encoding from bytes can't tell GBK from Big5 from CP437 art, so declared or recorded charsets decide |
| D52 | Static player counts (0.3.5): ≥ 90 samples in 48 h covering ≥ 47 h, all the same value above 0 (raised from ≥ 20 at your request: quiet small MUDs sit at one count overnight), are shown dimmed with a tooltip and left out of totals, the players sort and directory-wide figures (§10) | Some servers report a fixed MSSP `PLAYERS` value. With players as the default sort (D50), a frozen 500 would top the list and inflate the header total |
| D53 | Kinds, protocols, access and statuses are capitalized for people (0.3.5): `MUD`, `BBS`, `App`, `Pubnix`, `Other`; `SSH`, `Telnet`, `Telnet + TLS`, `TCP`; filter dropdown text likewise. Stored values, URLs, `data-*` attributes, option values, JSON and the feed's category term stay lowercase | Lowercase `mud` next to capitalized names read like a typo; changing only display text keeps every link and API stable |
| D54 | Uptime is never blank (0.3.5): computed from the daily figures plus today's raw checks, over the last 30 days or the days there are; under 24 hours of checks (or none) it reads "new", dimmed, with "Checked for less than a day"; "new" sorts after every figure (§12.5) | Seeded listings checked every 5 minutes for 14 hours showed nothing, which read as broken. A figure over fewer than 30 days is still the best number there is, and the title says how long |
| D55 | No count is a dimmed "–" with "This server doesn't report a player count (MSSP)", SSH apps included (0.3.5); D10 stands: no counts from login screens or `who` | An empty cell read like missing data. Login-screen counts are fragile and easy to fake; "counts come only from what the server reports via MSSP" is defensible |
| D56 | Listing details from the probe and MSSP (0.3.6): Charset, Protocols, Colour, Language, Online since and the SSH host key, observed beats reported, MSSP-only values marked "reported by the server", unknown omitted (§12.6). Revises D51: without a declared or recorded charset, a guarded detector (chardetng, GBK/Big5/EUC-KR only, error-free and ≥ 80 % CJK) decides before CP437 (§6.5) | Seeded CJK MUDs with no MSSP CHARSET and no directory record showed garbage; the guard keeps CP437 art CP437 (tested). Facts people check before connecting, from data we already have |
| D57 | A Language filter (0.3.6): MSSP LANGUAGE normalized to names ("en", "english" → English; "中文" → Chinese) in `app_meta.language`; `?language=english`; options are what live listings report, so client and server agree | You asked for one; about a third of servers report a language |
| D58 | English names and editorial descriptions (0.3.6): `apps.name_en` (after the name in the row, taking the tagline's place there; under the heading on the app page; searchable); descriptions written by tty.directory from sources (`ttyd editorial`, `description_source = 'editorial'`, sources admin-only in `description_refs`). A description written through the form is the owner's; the import never overwrites it | Seeded listings had no descriptions; we may not relicense the servers' own text under CC BY, so we write our own from facts, keep the sources, and let owners replace them |
| D59 | The greeting preview is the screen alone (0.3.6): no card, 1ch inner padding, one caption below on the app page and expanded row, nothing else in the popup. Line height is Geist Mono's cell (1.3 em, measured from the font, rounded down to whole pixels); box drawing comes from Geist Mono itself (a 4 KB subset loaded only for U+2500–259F) | Courier New, the old fallback for box drawing, lacks rounded and heavy lines and sits on a different baseline, so lines didn't join; Geist's own glyphs fill its cell exactly on every system |
| D60 | Page views (0.3.7) go to a self-hosted GoatCounter (pinned release, own user, own SQLite DB, localhost only, public read-only dashboard at stats.tty.directory), reported **server-side**: no script, no cookies, no CSP change. Counted: GET 200 HTML with `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`, not prefetches, to allowlisted public pages; sent: path without query, other-site referrer without query, user agent, IP. A bounded queue, a 2 s timeout, drops counted. GoatCounter keeps no individual page views (`hits` stays empty, checked nightly) and no IPs; its own retention is off because it would delete the aggregates too | You wanted page view totals to show sponsors; server-side keeps D13's promise of no third-party scripts and can't slow a page |
| D61 | Usage counters (0.3.7): sessions to our ssh/telnet per day with unique clients (SHA-256 of a per-day random salt and the IP; salt and hashes deleted when the day ends), and connect-command copies per listing per day (a same-origin beacon, rate-limited). Totals kept forever; an admin-only page at `/admin/stats` | How much the terminals and listings are used, without storing anything about anyone |

---

## 23. Definition of done (v1)
All milestones' acceptance criteria are met; `cargo fmt`, `clippy -D warnings` and tests are clean; the README is complete; deployed on the VPS with ≥ 100 live listings from the seed; `ssh tty.directory` and `telnet tty.directory` work on the standard ports; performance and accessibility targets are met and reported in `PROGRESS.md`.
