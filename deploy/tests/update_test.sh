#!/usr/bin/env bash
# Tests for deploy/update.sh: bash deploy/tests/update_test.sh   (Linux; no root, no network)
#
# Each case gets a fake server root in its own temp directory, and stand-ins for curl,
# systemctl and uname first on PATH. "ttyd" is a small shell script whose settings say how
# it behaves. Like the real one, it can migrate the database on start (writing a
# pre-migration backup first) and it refuses a database newer than it knows.

# shellcheck disable=SC2030,SC2031  # every case runs in its own subshell on purpose
set -uo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
UPDATE="$HERE/../update.sh"
ALL=$(mktemp -d)
trap 'rm -rf "$ALL"' EXIT

# ---- Fixture -------------------------------------------------------------------------------

# fake_ttyd <file> <version> <healthy: yes|no> <schema>
fake_ttyd() {
  cat >"$1" <<EOF
#!/bin/sh
# HEALTHY=$3
# SCHEMA=$4
[ "\$1" = --version ] && echo "ttyd $2 (abc1234)"
EOF
  chmod 755 "$1"
}

# make_release <version> <arch> <healthy> <schema>: tarball, checksum and API answer.
make_release() {
  local name="ttyd-$1-$2-linux" d="$CASE/build"
  rm -rf "$d" && mkdir -p "$d/$name/deploy/systemd" "$d/$name/seed"
  fake_ttyd "$d/$name/ttyd" "$1" "$3" "$4"
  echo "unit of $1" >"$d/$name/deploy/systemd/ttyd.service"
  echo "added by $1" >"$d/$name/deploy/systemd/added.service"
  cp "$UPDATE" "$d/$name/deploy/"
  echo "seed of $1" >"$d/$name/seed/sample.csv"
  tar -C "$d" -czf "$CASE/api/101" "$name"
  (cd "$CASE/api" && printf '%s  %s.tar.gz\n' "$(sha256sum 101 | cut -d' ' -f1)" "$name" >"102")
  # Shaped like GitHub's answer, with the decoys that matter to the parser.
  cat >"$CASE/api/v$1.json" <<EOF
{
  "url": "https://api.github.test/repos/o/r/releases/9",
  "assets_url": "https://api.github.test/repos/o/r/releases/9/assets",
  "tag_name": "v$1",
  "name": "v$1",
  "author": { "login": "o", "url": "https://api.github.test/users/o" },
  "assets": [
    { "url": "https://api.github.test/repos/o/r/releases/assets/900", "id": 900,
      "name": "ttyd-$1-other-linux.tar.gz",
      "uploader": { "login": "o", "url": "https://api.github.test/users/o" } },
    { "url": "https://api.github.test/repos/o/r/releases/assets/101", "id": 101,
      "name": "$name.tar.gz", "label": "" },
    { "url": "https://api.github.test/repos/o/r/releases/assets/102", "id": 102,
      "name": "$name.tar.gz.sha256" }
  ],
  "body": "notes, with \"name\": \"$name.tar.gz\" quoted"
}
EOF
}

setup() {
  CASE="$ALL/$1"
  ROOT="$CASE/root"
  export CASE ROOT
  mkdir -p "$CASE/api" "$CASE/bin" "$ROOT/usr/local/bin" "$ROOT/etc/systemd/system" \
    "$ROOT/etc/ttyd" "$ROOT/var/lib/ttyd/backups" "$ROOT/var/lock"
  echo aarch64 >"$CASE/arch"

  cat >"$CASE/bin/uname" <<'EOF'
#!/bin/sh
cat "$CASE/arch"
EOF
  # Health is what the installed "ttyd" says, if it was started. Everything else is the API.
  cat >"$CASE/bin/curl" <<'EOF'
#!/bin/bash
out="" url="" auth=""
echo "$*" >>"$CASE/curl.args"
while [ $# -gt 0 ]; do
  case "$1" in
    --output) out=$2; shift ;;
    --config) auth=$(cat "$2"); shift ;;
    --header | --retry | --connect-timeout | --max-time) shift ;;
    http*) url=$1 ;;
  esac
  shift
done
case "$url" in
  */healthz | */healthz\?*) [ "$(cat "$CASE/running" 2>/dev/null)" = healthy ]; exit ;;
esac
[ -z "$auth" ] || echo "$auth" >>"$CASE/auth.seen"
if [ -e "$CASE/private" ] && [ "$auth" != 'header = "Authorization: Bearer github_pat_TEST_1"' ]; then
  exit 22
fi
case "$url" in
  */releases/tags/*) f="$CASE/api/${url##*/}.json" ;;
  */releases/assets/*) f="$CASE/api/${url##*/}" ;;
  *) exit 22 ;;
esac
[ -e "$f" ] || exit 22
cp "$f" "$out"
EOF
  cat >"$CASE/bin/systemctl" <<'EOF'
#!/bin/bash
echo "$*" >>"$CASE/systemctl.log"
db="$ROOT/var/lib/ttyd/ttyd.sqlite"
start() {
  local bin="$ROOT/usr/local/bin/ttyd" mine have
  mine=$(sed -n 's/^# SCHEMA=//p' "$bin")
  have=$(sed -n 's/^schema //p' "$db")
  if [ "$have" -lt "$mine" ]; then
    mkdir -p "$ROOT/var/lib/ttyd/backups"
    n=$(ls "$ROOT/var/lib/ttyd/backups" | wc -l)
    cp "$db" "$ROOT/var/lib/ttyd/backups/pre-migrate-$mine-2026121${n}T000000Z.sqlite"
    sed -i "s/^schema .*/schema $mine/" "$db"
    echo "row written after the migration" >>"$db"
    echo wal >"$db-wal"
  elif [ "$have" -gt "$mine" ]; then
    echo "refused: migration $have is missing" >"$CASE/running"
    return
  fi
  if grep -q '^# HEALTHY=yes' "$bin"; then echo healthy; else echo broken; fi >"$CASE/running"
}
case "$1" in
  start | restart) if [ "$2" = ttyd ]; then start; else touch "$CASE/litestream"; fi ;;
  stop) if [ "$2" = ttyd ]; then echo stopped >"$CASE/running"; else rm -f "$CASE/litestream"; fi ;;
  is-active) [ -e "$CASE/litestream" ] ;;
esac
EOF
  chmod 755 "$CASE"/bin/*
}

# A server that runs 0.1.0 with database schema 8.
installed() {
  fake_ttyd "$ROOT/usr/local/bin/ttyd" 0.1.0 yes 8
  echo "unit of 0.1.0" >"$ROOT/etc/systemd/system/ttyd.service"
  printf 'schema 8\nprecious row\n' >"$ROOT/var/lib/ttyd/ttyd.sqlite"
  cp "$ROOT/var/lib/ttyd/ttyd.sqlite" "$ROOT/var/lib/ttyd/backups/pre-migrate-8-20261201T000000Z.sqlite"
  echo healthy >"$CASE/running"
}

run_update() {
  PATH="$CASE/bin:$PATH" TMPDIR="$CASE" TTYD_REPO=o/r TTYD_UPDATE_API=https://api.github.test \
    TTYD_UPDATE_ROOT="$ROOT" TTYD_UPDATE_HEALTH_SECS="${SECS:-5}" \
    bash "$UPDATE" "$@" >"$CASE/out" 2>&1
  CODE=$?
}

# ---- Assertions ------------------------------------------------------------------------------

fail() {
  echo "    $*"
  sed 's/^/    | /' "$CASE/out"
  exit 1
}
code() { [ "$CODE" -eq "$1" ] || fail "exit code $CODE, expected $1"; }
failed() { [ "$CODE" -ne 0 ] || fail "expected a failure"; }
says() { grep -qF -- "$1" "$CASE/out" || fail "the output doesn't say: $1"; }
version_is() {
  local v
  v=$("$1" --version)
  [ "$v" = "ttyd $2 (abc1234)" ] || fail "$1 is $v, expected $2"
}
untouched() {
  version_is "$ROOT/usr/local/bin/ttyd" 0.1.0
  [ ! -e "$ROOT/usr/local/bin/ttyd.prev" ] || fail "ttyd.prev was written"
  [ ! -e "$CASE/systemctl.log" ] || fail "systemctl was called: $(cat "$CASE/systemctl.log")"
  [ "$(cat "$ROOT/etc/systemd/system/ttyd.service")" = "unit of 0.1.0" ] || fail "the unit changed"
}
no_leftovers() {
  local l
  l=$(find "$CASE" -maxdepth 1 -name 'tmp.*')
  [ -z "$l" ] || fail "temp directory left behind: $l"
}

# ---- Cases -----------------------------------------------------------------------------------

t_update_works() {
  setup ok && installed
  make_release 0.2.0 aarch64 yes 8
  run_update 0.2.0
  code 0
  says "updated: ttyd 0.1.0 (abc1234) -> ttyd 0.2.0 (abc1234)"
  version_is "$ROOT/usr/local/bin/ttyd" 0.2.0
  version_is "$ROOT/usr/local/bin/ttyd.prev" 0.1.0
  [ "$(cat "$ROOT/etc/systemd/system/ttyd.service")" = "unit of 0.2.0" ] || fail "unit not installed"
  [ "$(cat "$CASE/systemctl.log")" = "$(printf 'daemon-reload\nrestart ttyd')" ] ||
    fail "systemctl calls: $(cat "$CASE/systemctl.log")"
  [ "$(cat "$ROOT/usr/share/ttyd/seed/sample.csv")" = "seed of 0.2.0" ] || fail "no seed"
  [ -e "$ROOT/usr/share/ttyd/deploy/update.sh" ] || fail "no update.sh for next time"
  no_leftovers
}

t_first_ever_migration() {
  # No backups directory yet: both an update that works and one that rolls back.
  setup nobackups && installed
  rm -r "$ROOT/var/lib/ttyd/backups"
  make_release 0.2.0 aarch64 no 9
  run_update 0.2.0
  code 1
  says "Rolled back: ttyd 0.1.0 (abc1234) is running again"
  grep -q "schema 8" "$ROOT/var/lib/ttyd/ttyd.sqlite" || fail "database not restored"
  rm -r "$ROOT/var/lib/ttyd/backups"
  make_release 0.3.0 aarch64 yes 9
  run_update 0.3.0
  code 0
  version_is "$ROOT/usr/local/bin/ttyd" 0.3.0
}

t_unexpected_errors_are_not_silent() {
  setup loud && installed
  make_release 0.2.0 aarch64 yes 8
  chmod 555 "$ROOT/usr/local/bin" # installing the binary fails
  run_update 0.2.0
  failed
  says "unexpected error in line"
  chmod 755 "$ROOT/usr/local/bin"
  version_is "$ROOT/usr/local/bin/ttyd" 0.1.0
}

t_v_prefix_and_x86() {
  setup x86 && installed
  echo x86_64 >"$CASE/arch"
  make_release 0.2.0 x86_64 yes 8
  run_update v0.2.0
  code 0
  version_is "$ROOT/usr/local/bin/ttyd" 0.2.0
}

t_checksum_mismatch_changes_nothing() {
  setup sum && installed
  make_release 0.2.0 aarch64 yes 8
  echo tampered >>"$CASE/api/101"
  run_update 0.2.0
  failed
  says "CHECKSUM MISMATCH"
  untouched
  no_leftovers
}

t_broken_checksum_file_changes_nothing() {
  setup sum2 && installed
  make_release 0.2.0 aarch64 yes 8
  echo "<html>not a checksum</html>" >"$CASE/api/102"
  run_update 0.2.0
  failed
  says "holds no SHA-256"
  untouched
}

t_unhealthy_release_rolls_back() {
  setup sick && installed
  make_release 0.2.0 aarch64 no 8
  run_update 0.2.0
  code 1
  says "UPDATE FAILED: ttyd 0.2.0 (abc1234) didn't become healthy"
  says "Rolled back: ttyd 0.1.0 (abc1234) is running again"
  version_is "$ROOT/usr/local/bin/ttyd" 0.1.0
  [ "$(cat "$CASE/running")" = healthy ] || fail "the old version isn't running"
  [ "$(cat "$ROOT/etc/systemd/system/ttyd.service")" = "unit of 0.1.0" ] || fail "old unit not restored"
  [ ! -e "$ROOT/etc/systemd/system/added.service" ] || fail "the new unit file stayed"
  grep -q "precious row" "$ROOT/var/lib/ttyd/ttyd.sqlite" || fail "database changed"
  [ -z "$(find "$ROOT/var/lib/ttyd" -name '*.failed-*')" ] || fail "database moved without a migration"
  no_leftovers
}

t_rollback_after_a_migration_restores_the_database() {
  setup migrated && installed
  touch "$CASE/litestream"
  make_release 0.2.0 aarch64 no 9
  run_update 0.2.0
  code 1
  says "this release migrated the database"
  says "Rolled back: ttyd 0.1.0 (abc1234) is running again"
  [ "$(cat "$CASE/running")" = healthy ] || fail "running: $(cat "$CASE/running")"
  local db="$ROOT/var/lib/ttyd/ttyd.sqlite" kept
  [ "$(cat "$db")" = "$(printf 'schema 8\nprecious row')" ] || fail "database: $(cat "$db")"
  [ ! -e "$db-wal" ] || fail "the new database's WAL is still next to the old one"
  kept=$(find "$ROOT/var/lib/ttyd" -name 'ttyd.sqlite.failed-*Z')
  grep -q "row written after the migration" "$kept" || fail "the migrated database wasn't kept"
  [ -e "$kept-wal" ] || fail "the migrated database's WAL wasn't kept"
  [ -e "$CASE/litestream" ] || fail "litestream wasn't started again"
  # Stopped while the file was swapped.
  grep -q "stop litestream" "$CASE/systemctl.log" || fail "litestream kept running"
}

t_successful_migration_keeps_the_new_database() {
  setup migrates && installed
  make_release 0.2.0 aarch64 yes 9
  run_update 0.2.0
  code 0
  grep -q "schema 9" "$ROOT/var/lib/ttyd/ttyd.sqlite" || fail "not migrated"
}

t_interrupt_rolls_back() {
  setup ctrlc && installed
  make_release 0.2.0 aarch64 no 8
  SECS=30 run_update 0.2.0 &
  local job=$!
  for _ in $(seq 1 50); do
    grep -q "waiting for" "$CASE/out" 2>/dev/null && break
    sleep 0.1
  done
  pkill -TERM -f "bash $UPDATE 0.2.0" || fail "update.sh isn't running"
  wait "$job"
  version_is "$ROOT/usr/local/bin/ttyd" 0.1.0
  [ "$(cat "$CASE/running")" = healthy ] || fail "the old version isn't running"
}

t_binary_for_another_machine_changes_nothing() {
  setup exec && installed
  make_release 0.2.0 aarch64 yes 8
  local name=ttyd-0.2.0-aarch64-linux
  printf '\177ELF garbage' >"$CASE/build/$name/ttyd"
  tar -C "$CASE/build" -czf "$CASE/api/101" "$name"
  (cd "$CASE/api" && printf '%s  %s.tar.gz\n' "$(sha256sum 101 | cut -d' ' -f1)" "$name" >"102")
  run_update 0.2.0
  failed
  says "doesn't run on this machine"
  untouched
}

t_unknown_release_and_bad_arguments() {
  setup args && installed
  run_update 9.9.9
  failed
  says "no release v9.9.9"
  run_update "../../evil"
  failed
  says "not a version"
  run_update
  failed
  says "usage:"
  echo riscv64 >"$CASE/arch"
  run_update 0.2.0
  failed
  says "no release is built for riscv64"
  untouched
}

t_private_repository() {
  setup private && installed
  touch "$CASE/private"
  make_release 0.2.0 aarch64 yes 8
  run_update 0.2.0
  failed
  says "a private repository needs"
  echo github_pat_TEST_1 >"$ROOT/etc/ttyd/github-token"
  chmod 644 "$ROOT/etc/ttyd/github-token"
  run_update 0.2.0
  failed
  says "chmod 600"
  untouched
  chmod 600 "$ROOT/etc/ttyd/github-token"
  run_update 0.2.0
  code 0
  version_is "$ROOT/usr/local/bin/ttyd" 0.2.0
  [ "$(wc -l <"$CASE/auth.seen")" -eq 3 ] || fail "the token wasn't sent with all 3 downloads"
  # Arguments are visible to every user in the process list.
  ! grep -q github_pat "$CASE/curl.args" || fail "the token was in curl's arguments"
  ! grep -q github_pat "$CASE/out" || fail "the token was printed"
}

t_first_install_starts_nothing() {
  setup first
  make_release 0.2.0 aarch64 yes 8
  run_update 0.2.0
  code 0
  says "Installed, not started"
  version_is "$ROOT/usr/local/bin/ttyd" 0.2.0
  [ -e "$ROOT/usr/share/ttyd/seed/sample.csv" ] || fail "no seed"
  [ "$(cat "$CASE/systemctl.log")" = daemon-reload ] || fail "systemctl: $(cat "$CASE/systemctl.log")"
}

t_same_version_again_does_nothing() {
  setup same && installed
  make_release 0.1.0 aarch64 yes 8
  run_update 0.1.0
  code 0
  says "nothing to do"
  untouched
}

# ---- Run -------------------------------------------------------------------------------------

bad=0
for t in $(declare -F | awk '$3 ~ /^t_/ { print $3 }'); do
  if ("$t"); then echo "ok    ${t#t_}"; else
    echo "FAIL  ${t#t_}"
    bad=$((bad + 1))
  fi
done
[ "$bad" -eq 0 ] || { echo "$bad failed"; exit 1; }
echo "all update.sh tests passed"
