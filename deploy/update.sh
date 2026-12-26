#!/usr/bin/env bash
# Installs or updates ttyd from a GitHub Release. Run on the server as root:
#
#   update.sh <version>        e.g. update.sh 0.2.0   (v0.2.0 works too)
#
# 1. Downloads the release for this machine's architecture and verifies its SHA-256.
# 2. Checks that the new binary runs here, before touching anything.
# 3. Keeps the current binary as /usr/local/bin/ttyd.prev, installs the new one and the
#    systemd unit files, and restarts ttyd (pending migrations, and the backup before them,
#    run on start).
# 4. Waits up to 30 s for /healthz. If it doesn't come up, everything goes back: the
#    previous binary, the previous unit files and, if this release migrated the database,
#    the database from the pre-migration backup (the old binary can't open the migrated
#    one). Then it exits non-zero.
#
# First install (no database yet): installs the files, starts nothing, prints what's next.
#
# Private repository: put a fine-grained read-only token in /etc/ttyd/github-token, mode
# 0600 (README "Deploy", step 3). A public repository needs none.
#
# The TTYD_UPDATE_* variables exist for deploy/tests/update_test.sh.

set -Eeuo pipefail
# No silent deaths: an unexpected failure says where it happened.
trap 'err "unexpected error in line $LINENO: $BASH_COMMAND"' ERR

REPO="${TTYD_REPO:-ludvigsandberg/tty.directory}"
API="${TTYD_UPDATE_API:-https://api.github.com}"
ROOT="${TTYD_UPDATE_ROOT:-}"
# backup=skip: a stale backup (/healthz's 503 for the uptime monitor) mustn't roll back an
# upgrade of a binary that works.
HEALTH_URL="${TTYD_UPDATE_HEALTH_URL:-http://127.0.0.1:8080/healthz?backup=skip}"
HEALTH_SECS="${TTYD_UPDATE_HEALTH_SECS:-30}"

BIN="$ROOT/usr/local/bin/ttyd"
PREV="$BIN.prev"
UNITS="$ROOT/etc/systemd/system"
SHARE="$ROOT/usr/share/ttyd"
TOKEN_FILE="$ROOT/etc/ttyd/github-token"
DATA="$ROOT/var/lib/ttyd"
DB="$DATA/ttyd.sqlite"

TMP=""
NEW_VERSION="" OLD_VERSION=""
SWAPPED=0 # 1 while the new files are in place but not yet proven healthy

say() { printf '%s\n' "$*"; }
err() { printf 'update.sh: %s\n' "$*" >&2; }
die() {
  err "$*"
  exit 1
}

# curl with the token, if there is one. The header goes in through a file descriptor, so
# the token never shows up in the process list. curl drops it when GitHub redirects the
# download to another host.
fetch() {
  if [ -n "$TOKEN" ]; then
    curl --fail --silent --show-error --location --retry 3 --connect-timeout 15 \
      --config <(printf 'header = "Authorization: Bearer %s"\n' "$TOKEN") "$@"
  else
    curl --fail --silent --show-error --location --retry 3 --connect-timeout 15 "$@"
  fi
}

read_token() {
  TOKEN=""
  [ -e "$TOKEN_FILE" ] || return 0
  local mode
  mode=$(stat -c %a "$TOKEN_FILE")
  case "$mode" in
    600 | 400) ;;
    *) die "$TOKEN_FILE has mode $mode; it holds a secret: chmod 600 $TOKEN_FILE" ;;
  esac
  TOKEN=$(tr -d '[:space:]' <"$TOKEN_FILE")
  case "$TOKEN" in
    "") die "$TOKEN_FILE is empty" ;;
    *[!A-Za-z0-9_]*) die "$TOKEN_FILE doesn't look like a GitHub token" ;;
  esac
}

# The API URL of the release asset named $1, from $TMP/release.json. (Assets of a private
# repository can only be downloaded through the API.) In each asset "url" comes before
# "name".
asset_url() {
  sed 's/[,{}]/\n/g' "$TMP/release.json" | awk -v want="$1" '
    /^[ \t]*"url"[ \t]*:[ \t]*"[^"]*\/releases\/assets\/[0-9]+"/ { split($0, a, "\""); url = a[4] }
    /^[ \t]*"name"[ \t]*:/ { split($0, a, "\""); if (a[4] == want) { print url; exit } }'
}

healthy_once() { curl --fail --silent --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; }

# Healthy means two good answers in a row, two seconds apart (a service that answers once
# and then dies isn't), within HEALTH_SECS.
wait_healthy() {
  local until=$((SECONDS + HEALTH_SECS)) streak=0
  while [ "$SECONDS" -lt "$until" ]; do
    if healthy_once; then
      streak=$((streak + 1))
      [ "$streak" -ge 2 ] && return 0
      sleep 2
    else
      streak=0
      sleep 1
    fi
  done
  return 1
}

# Atomic replace: ttyd may be running from the old file.
put_binary() {
  install -m 755 "$1" "$2.new"
  mv -f "$2.new" "$2"
}

pre_migration_backups() {
  # Created by the first migration: a new server doesn't have the directory yet.
  [ -d "$DATA/backups" ] || return 0
  find "$DATA/backups" -maxdepth 1 -name 'pre-migrate-*.sqlite' -printf '%f\n' | sort
}

# If this update migrated the database, put the pre-migration backup back. The migrated
# file is kept next to it. ttyd must be stopped.
restore_database() {
  local snapshot failed litestream=0
  # The oldest backup made during this update: a later one could come from a second start.
  snapshot=$(comm -13 "$TMP/backups.before" <(pre_migration_backups) | head -n 1)
  [ -n "$snapshot" ] || return 0
  failed="$DB.failed-$(date -u +%Y%m%dT%H%M%SZ)"
  err "this release migrated the database; restoring backups/$snapshot"
  if systemctl is-active --quiet litestream; then
    litestream=1
    systemctl stop litestream
  fi
  # Copy first, so a full disk can't leave the server without a database.
  cp -p "$DATA/backups/$snapshot" "$DB.restore" || return 1
  local side
  for side in "" -wal -shm; do
    if [ -e "$DB$side" ]; then mv -f "$DB$side" "$failed$side" || return 1; fi
  done
  mv -f "$DB.restore" "$DB" || return 1
  if [ "$litestream" = 1 ]; then systemctl start litestream || true; fi
  err "the migrated database is kept as $failed (anything written since the update"
  err "started is only there). Delete it, and its -wal and -shm, within 30 days."
}

rollback() {
  set +e
  trap - ERR # failures are handled (or reported) one by one here
  SWAPPED=0
  err "rolling back to $OLD_VERSION"
  systemctl stop ttyd
  put_binary "$PREV" "$BIN"
  local f name
  for f in "$TMP/new/deploy/systemd/"*; do
    name=$(basename "$f")
    if [ -e "$TMP/units.before/$name" ]; then
      install -m 644 "$TMP/units.before/$name" "$UNITS/$name"
    else
      rm -f "$UNITS/$name"
    fi
  done
  systemctl daemon-reload
  if ! restore_database; then
    err "RESTORING THE DATABASE FAILED. Look in $DATA and README \"Restore\"."
  fi
  # Clears the start limit that a crash loop may have hit.
  systemctl reset-failed ttyd 2>/dev/null
  systemctl start ttyd
  if wait_healthy; then
    err "UPDATE FAILED: $NEW_VERSION didn't become healthy within $HEALTH_SECS s."
    err "Rolled back: $OLD_VERSION is running again. Why it failed: journalctl -u ttyd -n 100"
  else
    err "UPDATE FAILED, AND $OLD_VERSION ISN'T HEALTHY EITHER. ttyd needs attention now:"
    err "systemctl status ttyd; journalctl -u ttyd -n 100"
  fi
}

# Runs however the script ends, also on Ctrl-C or a lost SSH connection.
cleanup() {
  local code=$?
  trap - EXIT
  trap '' INT TERM HUP
  if [ "$SWAPPED" = 1 ]; then
    rollback
    [ "$code" -ne 0 ] || code=1
  fi
  [ -z "$TMP" ] || rm -rf "$TMP"
  exit "$code"
}

install_files() {
  local f
  mkdir -p "$UNITS" "$(dirname "$BIN")"
  put_binary "$TMP/new/ttyd" "$BIN"
  for f in "$TMP/new/deploy/systemd/"*; do
    install -m 644 "$f" "$UNITS/$(basename "$f")"
  done
  systemctl daemon-reload
}

# The seed, example settings, Caddyfile and this script, for reference and the next update.
install_share() {
  mkdir -p "$SHARE"
  rm -rf "$SHARE/deploy.new"
  cp -r "$TMP/new/deploy" "$SHARE/deploy.new"
  rm -rf "$SHARE/deploy"
  mv "$SHARE/deploy.new" "$SHARE/deploy"
  install -D -m 644 "$TMP/new/seed/sample.csv" "$SHARE/seed/sample.csv"
}

main() {
  [ "$#" -eq 1 ] || die "usage: update.sh <version>   (e.g. 0.2.0)"
  local version="${1#v}" arch name url
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] ||
    die "not a version: $1 (expected e.g. 0.2.0)"
  [ -n "$ROOT" ] || [ "$(id -u)" -eq 0 ] || die "run as root (sudo)"
  case "$(uname -m)" in
    aarch64 | arm64) arch=aarch64 ;;
    x86_64 | amd64) arch=x86_64 ;;
    *) die "no release is built for $(uname -m) (only aarch64 and x86_64)" ;;
  esac

  TMP=$(mktemp -d)
  trap cleanup EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM

  exec 9>"$ROOT/var/lock/ttyd-update.lock"
  flock -n 9 || die "another update is running"

  # ---- Download and verify -------------------------------------------------------------
  read_token
  name="ttyd-$version-$arch-linux.tar.gz"
  say "downloading $name"
  if ! fetch --header 'Accept: application/vnd.github+json' --output "$TMP/release.json" \
    "$API/repos/$REPO/releases/tags/v$version"; then
    if [ -n "$TOKEN" ]; then
      die "no release v$version in $REPO, or the token can't read it (expired?)"
    fi
    die "no release v$version in $REPO (a private repository needs $TOKEN_FILE)"
  fi
  local asset
  for asset in "$name" "$name.sha256"; do
    url=$(asset_url "$asset")
    [ -n "$url" ] || die "release v$version has no asset $asset"
    fetch --header 'Accept: application/octet-stream' --output "$TMP/$asset" "$url" ||
      die "downloading $asset failed"
  done

  local want got
  want=$(awk 'NR == 1 { print $1 }' "$TMP/$name.sha256")
  got=$(sha256sum "$TMP/$name" | awk '{ print $1 }')
  [[ "$want" =~ ^[0-9a-f]{64}$ ]] || die "$name.sha256 holds no SHA-256; nothing was changed"
  [ "$want" = "$got" ] || die "CHECKSUM MISMATCH for $name; nothing was changed
  expected $want
  got      $got"
  say "checksum ok"

  mkdir "$TMP/new"
  tar -xzf "$TMP/$name" -C "$TMP/new" --strip-components=1 --no-same-owner
  NEW_VERSION=$("$TMP/new/ttyd" --version) ||
    die "the new binary doesn't run on this machine; nothing was changed"
  case "$NEW_VERSION" in
    "ttyd $version "*) ;;
    *) die "the release says it is \"$NEW_VERSION\", not $version; nothing was changed" ;;
  esac

  if [ -x "$BIN" ]; then
    # Releases from before `--version` had a commit still print something.
    OLD_VERSION=$("$BIN" --version 2>/dev/null) || OLD_VERSION="unknown version"
  else
    OLD_VERSION="none"
  fi
  say "old: $OLD_VERSION"
  say "new: $NEW_VERSION"

  # ---- First install: nothing to restart or roll back to --------------------------------
  if [ ! -e "$DB" ]; then
    install_files
    install_share
    say ""
    say "Installed, not started: there is no database at $DB."
    say "First install: continue with README \"Deploy\", step 3 (settings, then ttyd init)."
    say "If this server HAS been running, the database is missing: restore it, don't init."
    return 0
  fi

  if [ "$OLD_VERSION" = "$NEW_VERSION" ] && healthy_once; then
    say "already running $NEW_VERSION; nothing to do"
    return 0
  fi

  # ---- Swap, restart, check -------------------------------------------------------------
  [ -x "$BIN" ] || die "there is a database but no $BIN to roll back to; install it by hand first"
  mkdir "$TMP/units.before"
  local f
  for f in "$TMP/new/deploy/systemd/"*; do
    if [ -e "$UNITS/$(basename "$f")" ]; then cp -p "$UNITS/$(basename "$f")" "$TMP/units.before/"; fi
  done
  pre_migration_backups >"$TMP/backups.before"

  put_binary "$BIN" "$PREV"
  SWAPPED=1
  install_files
  say "restarting ttyd"
  systemctl restart ttyd
  say "waiting for $HEALTH_URL (up to $HEALTH_SECS s)"
  if ! wait_healthy; then
    exit 1 # cleanup() rolls back
  fi
  SWAPPED=0
  install_share
  say "updated: $OLD_VERSION -> $NEW_VERSION"
  say "the previous binary is $PREV"
}

# One function, called last: bash has read the whole file before anything runs, so the
# script can replace its own installed copy.
main "$@"
