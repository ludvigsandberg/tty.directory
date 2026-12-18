# tty.directory

Every live app you can ssh or telnet into (MUDs, BBSes, apps, pubnixes; raw TCP apps via `nc`
too), served as a
website and as read-only `ssh` and `telnet` interfaces. One Rust binary, SQLite.
`SPEC.md` is the specification; `PROGRESS.md` tracks the build.

- [Local development](#local-development)
- [Deploy](#deploy): [before you start](#before-you-start), [move the server's sshd](#1-move-the-servers-own-sshd-to-port-2200),
  [secrets](#2-secrets-and-the-github-app), [systemd (recommended)](#3-deploy-with-systemd-recommended)
  or [Docker Compose (alternative)](#alternative-deploy-with-docker-compose),
  [first data](#4-first-data-and-checks), [monitoring](#5-uptime-monitoring),
  [search engines](#6-search-engines)
- [Backups and restore](#backups-and-restore)
- [Upgrading](#upgrading), [releasing](#releasing), [building from source](#building-from-source-instead), [logs](#logs), [performance check](#performance-check)
- [Configuration reference](#configuration-reference), [troubleshooting](#troubleshooting)

---

## Local development

```sh
cp .env.example .env     # then fill in your values
cargo dev-install        # build, install to .dev/bin/ttyd(.exe)
.dev/bin/ttyd init       # first time: create ./data/ttyd.sqlite (dev `migrate`/`serve` also create it)
.dev/bin/ttyd import seed/sample.csv
.dev/bin/ttyd serve      # web :8080, ssh :2222, telnet :2323
```

`ttyd` reads `./.env` at startup (variables set in your shell win over it). `.env` is
gitignored; never commit secrets. In production (`TTYD_ENV=prod`) `.env` is ignored.

- For GitHub login, create a GitHub OAuth app with the callback URL
  `http://localhost:8080/auth/github/callback` and put its id and secret in `.env`.
- `cargo dev-install` is a cargo alias (`.cargo/config.toml`). Run the server from
  `.dev/bin`, not with `cargo run`: Windows locks a running `.exe`, which would block every
  later build. To pick up changes: Ctrl-C, `cargo dev-install`, start again.
- Open the site at exactly `http://localhost:8080` (`TTYD_BASE_URL`); forms from another
  address are refused as cross-site.
- `TTYD_PROBES=on` checks listed apps for real; `TTYD_DEV_FAKE_DATA=1` serves fixture data
  instead of the database.
- `.dev/bin/ttyd dev-login <name> [--admin]` prints a session cookie for a local test user.
  It needs `TTYD_DB_PATH` set explicitly (shell or `.env`), so it never writes into a
  database by default; point it at a scratch copy. Sessions last 24 hours.
- Terminal interfaces: `ssh -p 2222 localhost`, `telnet localhost 2323`.

Checks (all three must pass):

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

GitHub Actions runs the same three on every push and pull request (`.github/workflows/ci.yml`),
plus the tests of `deploy/update.sh` (`bash deploy/tests/update_test.sh`, Linux).

Dev-only tools (not shipped): `node scripts/browser_check.mjs <url> [out]` (headless Edge or
Chrome; screenshots to `out`, or to a new temp dir), `node scripts/make_og_image.mjs static/og.png`,
`scripts/check_fonts.py`, `node scripts/measure_badge_font.mjs > src/web/badge_widths.rs` (status
badge text widths; run from Git Bash or another POSIX shell, it needs Verdana). Dev tools and tests write only to paths you give them or to their
own temp dirs; `ttyd dev-login` needs `TTYD_DB_PATH` set explicitly.

---

## Deploy

One VPS runs everything: the website (behind Caddy for HTTPS), `ssh tty.directory` on
port 22 and `telnet tty.directory` on port 23. **systemd is the recommended install**: no
Docker, client IPv6 addresses are kept (per-IP limits stay per visitor), a missing database
stops cleanly without restart loops, and the unit is locked down. **Docker Compose** is a
supported alternative (step 3, alternative). Both use the same binary and settings; the
rest of this guide shows systemd commands, with Docker variants noted.

### Before you start

- A VPS (ARM64 or x86-64) with a public IPv4 (and ideally IPv6) address, Debian 12 or Ubuntu
  22.04+, 1 GB RAM is plenty. Root or sudo access, and **console access from your provider** (in case you
  lock yourself out of SSH; see step 1).
- The domain `tty.directory` (or yours) with DNS you control.
- An S3-compatible bucket for backups (Backblaze B2, Cloudflare R2, AWS S3, Wasabi,
  Hetzner…) with **server-side encryption turned on** and an access key limited to that
  bucket.

DNS records:

| Record | Value |
|---|---|
| `tty.directory` A / AAAA | the VPS addresses |
| `www.tty.directory` CNAME | `tty.directory` |
| Reverse DNS (PTR) of the VPS addresses | `probe.tty.directory` (set at your VPS provider; operators see it when our crawler connects, §6.4) |
| `probe.tty.directory` A / AAAA | the same addresses (so the PTR is confirmed) |

### 1. Move the server's own sshd to port 2200

tty.directory serves `ssh tty.directory` on port 22, so the VPS's own SSH server must move
**first**. Do it carefully: a mistake here locks you out.

a. **Find out who owns the port**, because it decides how a port change is applied:

```sh
systemctl is-active ssh.socket
```

| Answer | Mode | Apply a port change with |
|---|---|---|
| `active` | Socket activation (Ubuntu 22.10 and later, incl. 24.04): systemd holds the port, so restarting `ssh` does **not** change it | `sudo systemctl daemon-reload && sudo systemctl restart ssh.socket` |
| `inactive` (or anything else) | Classic (Debian 12, older Ubuntu): sshd holds the port | `sudo systemctl restart ssh` |

```sh
# b. Allow the new port in the firewall BEFORE changing anything.
sudo ufw allow 2200/tcp          # if you use ufw; or your provider's firewall

# c. Listen on 2200 as well as 22 (keep 22 for now).
printf 'Port 22\nPort 2200\n' | sudo tee /etc/ssh/sshd_config.d/10-port.conf

# Check the config, then apply it the way this server needs (the table above).
sudo sshd -t && if systemctl is-active --quiet ssh.socket; then
  sudo systemctl daemon-reload && sudo systemctl restart ssh.socket
else
  sudo systemctl restart ssh
fi

# Verify: both :22 and :2200 must be listed (held by "systemd" and/or "sshd").
sudo ss -tlnp | grep -E ':(22|2200)\b'
```

d. **Keep your current session open.** From your computer, open a *second* session:
`ssh -p 2200 you@your-vps`. Only continue if it works.

```sh
# e. Now drop port 22.
echo 'Port 2200' | sudo tee /etc/ssh/sshd_config.d/10-port.conf

# Check and apply, as before.
sudo sshd -t && if systemctl is-active --quiet ssh.socket; then
  sudo systemctl daemon-reload && sudo systemctl restart ssh.socket
else
  sudo systemctl restart ssh
fi

# Verify: only :2200 may be listed. If :22 is still there, tty.directory can't start.
sudo ss -tlnp | grep -E ':(22|2200)\b'
```

f. Test again from a third terminal: `ssh -p 2200 you@your-vps`. Put `Port 2200` in your
local `~/.ssh/config` for this host. If anything fails, use your provider's web console:
`sudo rm /etc/ssh/sshd_config.d/10-port.conf`, then apply it with the command for your mode
from the table.

Open the public ports: `sudo ufw allow 22/tcp && sudo ufw allow 23/tcp && sudo ufw allow 80,443/tcp && sudo ufw allow 443/udp`.

### 2. Secrets and the GitHub app

- Create a **production** GitHub OAuth app (github.com → Settings → Developer settings →
  OAuth Apps) with the callback URL `https://tty.directory/auth/github/callback`.
- Generate the session key: `openssl rand -hex 64` (128 hex characters).
- Find your numeric GitHub id at `https://api.github.com/users/<login>` (`"id"`).

These go into the settings file (`/etc/ttyd/env` for systemd, `deploy/ttyd.env` for Docker;
template: `deploy/ttyd.env.example`). Make it readable only by root: `chmod 600`. Never
commit it.

### 3. Deploy with systemd (recommended)

Releases are built by GitHub Actions and installed with `deploy/update.sh`, which picks the
right binary for the server (ARM64 or x86-64), checks its SHA-256 and installs it. **The
server needs no Rust toolchain**, compiler or clone of the repository. It needs Ubuntu 22.04+
or Debian 12 (glibc 2.35 or newer). If there's no release yet, [make one](#releasing) first.

```sh
sudo apt install -y curl caddy rclone

# Download the install script from the release's tag, then run it.
V=0.1.0
curl -fsSLO "https://raw.githubusercontent.com/ludvigsandberg/tty.directory/v$V/deploy/update.sh"
sudo bash update.sh "$V"        # "Installed, not started": there is no database yet
ttyd --version                  # e.g. ttyd 0.1.0 (43a09d6)

# Settings. The examples are now in /usr/share/ttyd/deploy.
sudo useradd --system --home /var/lib/ttyd --shell /usr/sbin/nologin ttyd
sudo mkdir -p /etc/ttyd
sudo install -m 600 /usr/share/ttyd/deploy/ttyd.env.example /etc/ttyd/env
echo 'TTYD_TRUSTED_PROXIES=127.0.0.1' | sudo tee -a /etc/ttyd/env
sudo nano /etc/ttyd/env         # fill in (step 2)
sudo install -m 644 /usr/share/ttyd/deploy/Caddyfile /etc/caddy/Caddyfile

# First deploy only: create the database, then import the seed.
sudo install -d -o ttyd -g ttyd -m 750 /var/lib/ttyd
sudo -u ttyd env TTYD_ENV=prod TTYD_DB_PATH=/var/lib/ttyd/ttyd.sqlite ttyd init
sudo -u ttyd env TTYD_ENV=prod TTYD_DB_PATH=/var/lib/ttyd/ttyd.sqlite ttyd import /usr/share/ttyd/seed/sample.csv

sudo systemctl enable --now ttyd       # applies any pending migrations on start
sudo systemctl reload caddy
systemctl status ttyd --no-pager && journalctl -u ttyd -n 30 --no-pager
```

**If the repository is private**, the server needs a read-only token (a public one needs
none; skip this):

1. On GitHub: Settings → Developer settings → Personal access tokens → **Fine-grained
   tokens** → Generate new token.
2. Repository access: **Only select repositories** → this repository only. Permissions →
   Repository permissions → **Contents: Read-only**. Nothing else (Metadata: Read-only is
   added by itself). Pick an expiry date and note it: updates fail when the token expires.
3. On the server, store it so that only root can read it:

   ```sh
   sudo install -d /etc/ttyd && sudo install -m 600 /dev/null /etc/ttyd/github-token
   sudo nano /etc/ttyd/github-token      # paste the token, save
   ```

`update.sh` uses that file by itself, and refuses to run if others can read it. The script
itself can't be fetched with a plain `curl` either in that case; copy it from your computer:
`scp -P 2200 deploy/update.sh you@your-vps:`.

The unit runs as user `ttyd` with only `CAP_NET_BIND_SERVICE` (for ports 22/23) and a
locked-down filesystem: it can write only `/var/lib/ttyd`. `enable` makes it start at boot.

`ttyd init` is for the first deploy only. In production `ttyd serve` and `ttyd migrate`
**never create a database**: if `/var/lib/ttyd/ttyd.sqlite` is missing they exit with
`database not found at …; run `ttyd init` for a first deploy` (code 78, which the unit
doesn't restart on, so `systemctl status ttyd` shows it failed with that message). On a
server that has been running, that means a wrong path or lost data: [restore](#restore),
don't `init`.

Then set up Litestream and the nightly timer (see [Backups](#backups-and-restore)).

### Alternative: deploy with Docker Compose

Use this instead of step 3 if you prefer Docker. Everything else in this guide applies,
with the Docker variants noted where commands differ.

```sh
sudo apt install -y docker.io docker-compose-v2 git
sudo git clone https://github.com/<you>/tty.directory /opt/ttyd && cd /opt/ttyd/deploy
sudo cp ttyd.env.example ttyd.env && sudo cp litestream.env.example litestream.env
sudo chmod 600 ttyd.env litestream.env
sudo nano ttyd.env litestream.env          # fill in (step 2 and "Backups")
sudo mkdir -p data && sudo chown 10001:10001 data   # the app's unprivileged user
sudo GIT_COMMIT=$(git rev-parse HEAD) docker compose build
sudo docker compose run --rm ttyd init      # creates /data/ttyd.sqlite; refuses if one exists
sudo docker compose run --rm ttyd import /usr/share/ttyd/seed/sample.csv
sudo docker compose up -d
```

`ttyd init` is for the first deploy only. In production `ttyd serve` (and `ttyd migrate`)
**never create a database**: if the file at `TTYD_DB_PATH` is missing they stop with
`database not found at <path>; run `ttyd init` for a first deploy` (exit code 78), instead of
starting an empty site. If you ever see that on a server that has been running, don't run
`init`: the volume or path is wrong, or the data is gone ([Restore](#restore)).

The `ttyd` service uses `restart: on-failure:3`: after a failing exit Docker restarts it at
most three times, then leaves it stopped (`docker compose ps` shows it exited; the reason is
in `docker compose logs ttyd`). Fix the cause, then `docker compose up -d`. Caddy and
Litestream keep `unless-stopped`.

What runs: `ttyd` (host ports 22 and 23 mapped to the container's 2222 and 2323; the web
port is only reachable by Caddy), `caddy` (HTTPS with automatic certificates) and
`litestream` (continuous backups). The container runs as an unprivileged user; data lives
in `/opt/ttyd/deploy/data`. Edit `Caddyfile.docker` if your domain isn't `tty.directory`.

Note: Docker preserves client IPv4 addresses on published ports; for IPv6 clients it may
not (they can share one rate-limit bucket). The systemd install doesn't have this caveat.
Also check once that `ttyd` comes back after a reboot with this restart policy.

Then set up the nightly backup timer (see [Backups](#backups-and-restore)).

### 4. First data and checks

- `curl -s https://tty.directory/healthz` → `ok db; scheduler heartbeat …`
- The first start logs `WARNING: THE DATABASE HAS NO LIVE APPS (…)`: expected until the
  imported apps pass their checks (about 5 minutes). On any later start that warning means
  `TTYD_DB_PATH` points at the wrong file or the data is gone: stop and [restore](#restore).
- `ssh tty.directory` and `telnet tty.directory` show the directory.
- Log in on the website with GitHub; your account is admin if its id is in
  `TTYD_ADMIN_GITHUB_IDS` (check `/admin`).
- New imports show up as they pass their checks (about 5 minutes).
- Write down the SSH host key fingerprint the server logs at start (`ssh listening …
  host_key=SHA256:…`) and publish it on `/about` if you like; then **back up the key** (below).

### 5. Uptime monitoring

Point an external uptime monitor (Uptime Kuma on another machine, UptimeRobot,
Healthchecks.io, Better Stack…) at `https://tty.directory/healthz` every minute. It returns
`200` only when the database answers and the probe scheduler is alive (heartbeat under
2 minutes old), and `503` otherwise. Also monitor TCP port 22 if your monitor can.

### 6. Search engines

The site tells crawlers about itself (`/robots.txt`, `/sitemap.xml`, `/llms.txt`); these
steps make new listings show up in search within hours instead of weeks.

1. **IndexNow** (Bing, Yandex, Seznam and others share it). Generate a key and add it to the
   settings file, then restart:
   ```sh
   echo "TTYD_INDEXNOW_KEY=$(openssl rand -hex 16)" | sudo tee -a /etc/ttyd/env   # or deploy/ttyd.env
   ```
   Check that `https://tty.directory/<key>.txt` returns the key. The log says `indexnow on`
   at start (otherwise `indexnow off` with the reason). Every 5 minutes the server sends
   the URLs that are new, changed or gone since the last run; the first run after a start
   only records the current state. Accepted pings log `indexnow: ping accepted`.
2. **Google Search Console** (search.google.com/search-console): add a *Domain* property
   for `tty.directory`, verify it with the DNS TXT record it gives you, then under
   *Sitemaps* submit `https://tty.directory/sitemap.xml`. Google doesn't use IndexNow; the
   sitemap is how it finds new listings.
3. **Bing Webmaster Tools** (bing.com/webmasters): sign in and *Import from Google Search
   Console* (or add the site and verify by DNS), then submit the same sitemap. After the
   first IndexNow pings, *IndexNow* in the menu shows the URLs received.

---

## Backups and restore

Three layers. No copy is kept longer than **30 days** (the promise on `/privacy`: a deleted
account disappears from every backup within that window).

| Layer | What | Where | Kept |
|---|---|---|---|
| Continuous | Litestream streams every change | your bucket, `ttyd/` | 7 days (`retention: 168h`) |
| Nightly | `ttyd backup`: a checked, zstd-compressed snapshot | the server, `backups/` | newest 3 |
| Nightly off-site | the same snapshots, rclone | your bucket, `ttyd-backups/nightly/` | 14 days (`rclone delete --min-age 14d`) |

Pre-migration copies (`backups/pre-migrate-*.sqlite`, uncompressed so `update.sh` can roll
back quickly) are deleted after 30 days.

**Encryption:** turn on server-side encryption for the bucket at your provider (B2: "Default
Encryption" on the bucket; R2: always on; AWS S3: SSE-S3, the default; Wasabi/Hetzner: on by
default). All transfers use HTTPS. Use an access key that can only reach this bucket.

**Expected size** (D44; measured with the real table layout, assuming every app reports
players, so an upper bound). History is kept: checks for 90 days (about 640 MB at 500 apps,
reached after 90 days, then flat), player counts and daily figures forever (about 135 MB a
year at 500 apps). A nightly copy compresses about 2.7×.

| At 500 apps | Year 1 | Year 3 | Year 5 |
|---|---|---|---|
| Database | 0.8 GB | 1.05 GB | 1.3 GB |
| Server, with 3 nightly copies | ~1.7 GB | ~2.2 GB | ~2.8 GB |
| Bucket: 14 nightly copies + 7 days of Litestream | ~7 GB | ~9 GB | ~12 GB |

Add one uncompressed database for 30 days after a release that migrates, and one more while
a restore runs. Litestream's WAL uploads depend on how often the server writes, not on how
long history is kept: look at the bucket's size after a week to see what they add.

**Litestream** (continuous). Settings in `/etc/ttyd/litestream.env` (systemd) or
`deploy/litestream.env` (Docker), template `deploy/litestream.env.example`; config
`deploy/litestream.yml`. Use Litestream **0.3.13**: the config and commands here are for
0.3, and 0.5 changed both.

- systemd: install the 0.3.13 `.deb` for your CPU (`uname -m`: `x86_64` → `amd64`,
  `aarch64` → `arm64`) from github.com/benbjohnson/litestream/releases, then:

  ```sh
  sudo install -m 600 -o ttyd /usr/share/ttyd/deploy/litestream.env.example /etc/ttyd/litestream.env
  sudo install -m 644 /usr/share/ttyd/deploy/litestream.yml /etc/ttyd/litestream.yml
  sudo nano /etc/ttyd/litestream.env   # bucket, keys; LITESTREAM_DB_PATH=/var/lib/ttyd/ttyd.sqlite
  sudo systemctl enable --now litestream
  ```

- Docker: already running as the `litestream` service.
- Check (the commands need the settings file loaded; the service loads it itself):

  ```sh
  sudo -u ttyd sh -c 'set -a; . /etc/ttyd/litestream.env; litestream snapshots -config /etc/ttyd/litestream.yml /var/lib/ttyd/ttyd.sqlite'
  ```

  (Docker: `docker compose exec litestream litestream snapshots /data/ttyd.sqlite`.)
  A `401 Unauthorized` means the key pair is wrong: the access key ID is not the account ID
  in the endpoint URL.

**Nightly snapshot** (`ttyd backup <dir> --keep 3`): `VACUUM INTO` a temporary file (safe
while the server runs), `PRAGMA integrity_check`, compress with zstd, unpack the result once
to check it matches, then `ttyd-YYYYMMDDTHHMMSSZ.sqlite.zst`; all but the newest 3 copies
are deleted (older uncompressed `.sqlite` copies count too, so the first run after upgrading
clears them). The timer also copies them off-site and deletes off-site copies older than 14
days.

```sh
sudo rclone config        # create a remote named "offsite" for your bucket
sudo systemctl enable --now ttyd-backup.timer
sudo systemctl start ttyd-backup.service && journalctl -u ttyd-backup -n 20
```

Docker: edit `/etc/systemd/system/ttyd-backup.service` as its comments say (run `ttyd backup`
through `docker compose exec`, paths under `/opt/ttyd/deploy/data`).

**The SSH host key** (`ssh_host_ed25519` in the data directory) identifies
`ssh tty.directory` to every visitor. If it changes, every returning user gets OpenSSH's
"REMOTE HOST IDENTIFICATION HAS CHANGED" warning, the kind of message that rightly makes
people think they're being attacked. It's created once, on first start. **Back it up once,
encrypted, alongside your other secrets** (e.g. `age -p ssh_host_ed25519 > host_key.age`, or
in your password manager), and restore it before starting a replacement server. It isn't in
Litestream (that copies only the database), and the nightly snapshot doesn't include it
either.

### Restore

From Litestream (to the latest moment):

```sh
sudo systemctl stop ttyd litestream          # Docker: docker compose stop ttyd litestream
sudo -u ttyd sh -c 'set -a; . /etc/ttyd/litestream.env; litestream restore -config /etc/ttyd/litestream.yml -o /var/lib/ttyd/restore.sqlite /var/lib/ttyd/ttyd.sqlite'
sudo -u ttyd ttyd check /var/lib/ttyd/restore.sqlite   # → "integrity ok"
#   Docker: docker compose run --rm litestream restore -o /data/restore.sqlite /data/ttyd.sqlite
```

From a nightly snapshot (compressed; `ttyd restore` unpacks it, checks it, and refuses to
overwrite anything):

```sh
sudo systemctl stop ttyd litestream
ls /var/lib/ttyd/backups/                                       # or, off-site:
sudo rclone copy offsite:ttyd-backups/nightly/ttyd-<stamp>.sqlite.zst /var/lib/ttyd/backups/
sudo chown ttyd:ttyd /var/lib/ttyd/backups/*
sudo -u ttyd ttyd restore /var/lib/ttyd/backups/ttyd-<stamp>.sqlite.zst /var/lib/ttyd/restore.sqlite
```

`ttyd check <file>` also reads a `.sqlite.zst` as it is (it unpacks to a temporary file next
to it and deletes that afterwards), and `ttyd restore` takes an uncompressed `.sqlite` too.

Then, for either:

```sh
sudo mv /var/lib/ttyd/ttyd.sqlite /var/lib/ttyd/ttyd.sqlite.broken
sudo rm -f /var/lib/ttyd/ttyd.sqlite-wal /var/lib/ttyd/ttyd.sqlite-shm
sudo mv /var/lib/ttyd/restore.sqlite /var/lib/ttyd/ttyd.sqlite
sudo chown ttyd:ttyd /var/lib/ttyd/ttyd.sqlite
sudo systemctl start ttyd litestream         # migrations run on start
```

On a new server: restore the host key file first, then the database, then start.

**Practise it.** Restore both kinds into a scratch directory now and then, and check one
serves (as root; nothing here touches the live database):

```sh
mkdir /tmp/restore-test && cd /tmp/restore-test
# The newest nightly copy, compressed:
ttyd restore "$(ls /var/lib/ttyd/backups/ttyd-*.sqlite.zst | tail -n 1)" ./nightly.sqlite
# Litestream, to the latest moment:
sh -c 'set -a; . /etc/ttyd/litestream.env; litestream restore -config /etc/ttyd/litestream.yml -o ./ttyd.sqlite /var/lib/ttyd/ttyd.sqlite'
ttyd check ./ttyd.sqlite
TTYD_ENV=dev TTYD_DB_PATH=./ttyd.sqlite TTYD_HTTP_ADDR=127.0.0.1:18080 \
  TTYD_SSH_ADDR=127.0.0.1:12222 TTYD_TELNET_ADDR=127.0.0.1:12323 TTYD_PROBES=off ttyd serve &
curl -s http://127.0.0.1:18080/healthz && curl -s http://127.0.0.1:18080/ | grep -c 'class="row"'
kill %1; cd / && rm -rf /tmp/restore-test
```

---

## Upgrading

systemd (recommended): [tag a release](#releasing), then on the server:

```sh
sudo bash /usr/share/ttyd/deploy/update.sh 0.2.0
```

It downloads and verifies the release, checks that the new binary runs on this server, keeps
the old one as `/usr/local/bin/ttyd.prev`, installs the binary and the unit files, restarts
`ttyd` and waits up to 30 seconds for `/healthz`. It prints the old and the new version.

**If the new version doesn't become healthy, it rolls back by itself** and exits non-zero: the
previous binary and unit files return, and `ttyd` is started again. If the release had also
migrated the database, the [pre-migration backup](#migrations) is put back too, because an
older `ttyd` refuses a newer database. The migrated file stays as
`/var/lib/ttyd/ttyd.sqlite.failed-<time>`: anything written in those seconds is only there.
Delete it (with its `-wal` and `-shm`) within 30 days, the `/privacy` promise. See why it
failed with `journalctl -u ttyd -n 100`.

The checksum protects against a broken download. It is published next to the file, so it
doesn't protect against someone who controls the GitHub repository.

Docker Compose (alternative):

```sh
cd /opt/ttyd && sudo git pull && cd deploy && sudo GIT_COMMIT=$(git rev-parse HEAD) docker compose build && sudo docker compose up -d
```

Upgrades never use `ttyd init` (it refuses an existing database anyway); in production
`serve` and `migrate` work only on an existing database.

### Migrations

Migrations run automatically on start (`ttyd serve`) and with `ttyd migrate`. **Before
applying any pending migration, `ttyd` writes a checked snapshot** to
`backups/pre-migrate-<version>-<UTC time>.sqlite` next to the database (the same
`VACUUM INTO` + `PRAGMA integrity_check` as `ttyd backup`). If that snapshot can't be written,
`ttyd` refuses to migrate and doesn't start: fix the cause (usually disk space or permissions
on the data directory) and start again. To undo a migration by hand later, stop `ttyd`, restore
that file as in [Restore](#restore), and run the previous release.

Pre-migration snapshots are deleted after 30 days by the nightly `ttyd backup` run (the
`/privacy` promise). A brand-new database has nothing to back up, so none is written.

### Releasing

On your computer, with everything committed and pushed:

```sh
# 1. Set the new version in Cargo.toml, then update Cargo.lock and commit both.
#    (The first release is the 0.1.0 already in Cargo.toml: skip to 2.)
cargo check && git commit -am "Release 0.2.0" && git push
# 2. Tag it. The tag must be "v" plus the version in Cargo.toml.
git tag v0.2.0 && git push origin v0.2.0
```

The Release workflow (`.github/workflows/release.yml`) runs the same checks as CI, builds
natively for ARM64 and x86-64 on Ubuntu 22.04, runs the test suite on ARM64 too, starts each
binary once, and publishes a GitHub Release with
`ttyd-<version>-{aarch64,x86_64}-linux.tar.gz` and their `.sha256` files. Follow it under the
repository's Actions tab. If it fails, nothing is published.

GitHub removes its Ubuntu 22.04 runners on **17 April 2027** (with planned failures from 23
March). Before then, switch the two runners as described at the top of `release.yml`.

### Building from source instead

You can build on the server or any Linux machine with the same CPU type and the same or an
older distribution. It needs Rust and, for the release build, a few GB of disk and memory.

```sh
sudo apt install -y build-essential curl git
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
git clone https://github.com/ludvigsandberg/tty.directory && cd tty.directory   # later: git pull
cargo build --release --locked
sudo install -m 755 target/release/ttyd /usr/local/bin/ttyd
sudo install -m 644 deploy/systemd/*.service deploy/systemd/*.timer /etc/systemd/system/
sudo install -D -m 644 -t /usr/share/ttyd/deploy deploy/Caddyfile deploy/*.example deploy/*.yml deploy/update.sh
sudo install -D -m 644 seed/sample.csv /usr/share/ttyd/seed/sample.csv
sudo systemctl daemon-reload
```

For a first install, continue in step 3 at "Settings". For an upgrade,
`sudo systemctl restart ttyd`; there is no automatic rollback this way.

## Logs

`journalctl -u ttyd` (systemd) or `docker compose logs ttyd` (Docker). Logs are JSON in
production and contain no visitor addresses, tokens or credentials. Every 5 minutes a
`counters` line reports probes run/ok/failed, active ssh/telnet sessions, submissions and
rate-limited requests. Keep logs short: for journald set `MaxRetentionSec=14day` in
`/etc/systemd/journald.conf`; Docker's limits are in `compose.yml`. Caddy's access log is
off (`deploy/Caddyfile`).

## Performance check

The budget (SPEC §12.10) is checked by `cargo test` for sizes. Render time is measured on
the server itself, against the real data:

```sh
for i in $(seq 1 200); do curl -s -o /dev/null -w '%{time_starttransfer}\n' http://127.0.0.1:8080/; done \
  | sort -n | awk '{a[NR]=$1} END {print "p50", a[int(NR*0.5)]*1000 " ms", "p95", a[int(NR*0.95)]*1000 " ms"}'
```

(Docker: run it inside the network, e.g. `docker compose exec caddy sh -c '…' ` with
`http://ttyd:8080/`.) Target: p95 ≤ 20 ms.

---

## Configuration reference

All settings are environment variables (SPEC §3.4). In production they come from
`/etc/ttyd/env` (systemd) or `deploy/ttyd.env` (Docker); `.env` files are ignored there.

| Variable | Default | Notes |
|---|---|---|
| `TTYD_ENV` | `dev` | `prod` in production: JSON logs, Secure cookies, HSTS, required secrets |
| `TTYD_BASE_URL` | `http://localhost:8080` | the public address; OAuth callback, feeds, canonical links |
| `TTYD_HTTP_ADDR` | `127.0.0.1:8080` | web listener (behind Caddy) |
| `TTYD_SSH_ADDR` | `0.0.0.0:2222` | `0.0.0.0:22` in production (Docker maps 22 → 2222) |
| `TTYD_TELNET_ADDR` | `0.0.0.0:2323` | `0.0.0.0:23` in production |
| `TTYD_DB_PATH` | `./data/ttyd.sqlite` | |
| `TTYD_SSH_HOST_KEY` | `./data/ssh_host_ed25519` | created on first start; back it up |
| `TTYD_SESSION_KEY` | random in dev | **required in prod**: 128 hex characters (`openssl rand -hex 64`) |
| `TTYD_GITHUB_CLIENT_ID`, `TTYD_GITHUB_CLIENT_SECRET` | — | **required in prod** |
| `TTYD_ADMIN_GITHUB_IDS` | — | comma-separated numeric GitHub ids |
| `TTYD_ADMIN_CONTACT` | — | **required in prod**: email or https:// URL, shown on `/about/crawler` and `/privacy` |
| `TTYD_PROBES` | off in dev, on in prod | run the liveness/MSSP scheduler |
| `TTYD_PROBE_INTERVAL_SECS` | `300` | liveness checks |
| `TTYD_META_INTERVAL_SECS` | `1800` | MSSP checks |
| `TTYD_PROBE_CONCURRENCY` | `16` | |
| `TTYD_MIN_ACCOUNT_AGE_DAYS` | `30` | GitHub account age to submit and like |
| `TTYD_CRAWLER_CONTACT_URL` | `${BASE_URL}/about/crawler` | in the probe's identification |
| `TTYD_TRUSTED_PROXIES` | — | IPs whose `X-Forwarded-For` is trusted: `127.0.0.1` with Caddy on the host; Compose sets Caddy's |
| `TTYD_SELF_IPS` | — | this server's public IPs; probes never connect to them |
| `TTYD_LIMIT_SUBMISSIONS_PER_DAY` | `5` | per user |
| `TTYD_LIMIT_VERIFYING` | `3` | per user, at once |
| `TTYD_LIMIT_SUBMIT_PER_HOUR`, `_LIKE_PER_HOUR`, `_LOGIN_PER_HOUR` | `10`, `60`, `20` | per IP |
| `TTYD_INDEXNOW_KEY` | — | IndexNow key, 8–128 of `A-Z a-z 0-9 -` (see [Search engines](#6-search-engines)); pings only in prod with an https base URL |
| `TTYD_DEV_FAKE_DATA` | — | dev only: serve fixture data |

Litestream reads `LITESTREAM_ACCESS_KEY_ID`, `LITESTREAM_SECRET_ACCESS_KEY`,
`LITESTREAM_BUCKET`, `LITESTREAM_ENDPOINT`, `LITESTREAM_REGION` and `LITESTREAM_DB_PATH`.

## Troubleshooting

- **`missing required configuration in prod: …`**: a required variable is empty in the
  settings file.
- **Port 22 already in use**: the VPS's own sshd still listens there (step 1). Check with
  `sudo ss -tlnp | grep ':22\b'`; if it's held by `systemd`, the server uses socket
  activation and needs `sudo systemctl daemon-reload && sudo systemctl restart ssh.socket`.
- **Logging in fails with "That didn't work"**: the site was opened at an address other than
  `TTYD_BASE_URL`, or the GitHub app's callback URL doesn't match.
- **Everyone shares one rate limit**: `TTYD_TRUSTED_PROXIES` doesn't name your proxy, so all
  requests look like they come from it.
- **New listings never go live**: `TTYD_PROBES` is off, or outbound connections are blocked
  by the VPS firewall.
- **Users report a changed host key**: the SSH host key was lost; restore it from your
  encrypted backup.
- **`/healthz` returns 503 "scheduler stalled"**: check `journalctl -u ttyd` for errors; restart
  the service.
