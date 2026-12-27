#!/bin/sh
# Nightly GoatCounter backup (D60), run as root by ttyd-backup.service before it touches the
# "verified" marker, so a failure here reaches /healthz like any other backup failure.
#   1. a checked snapshot of GoatCounter's database (14 kept locally);
#   2. GoatCounter must not store individual page views: its `hits` table stays empty
#      (aggregates only, the /privacy promise). A GoatCounter update that started filling it
#      fails the job here;
#   3. copied off-site with rclone; off-site copies older than 30 days deleted;
#   4. restore drill: the newest off-site copy fetched back and integrity-checked.
# Skips quietly when GoatCounter isn't installed.
set -eu

DB=/var/lib/goatcounter/goatcounter.sqlite3
DIR=/var/lib/goatcounter/backups
REMOTE=offsite:ttyd-backups/goatcounter

[ -f "$DB" ] || { echo "goatcounter: not installed, skipping"; exit 0; }
mkdir -p "$DIR"
chown goatcounter:goatcounter "$DIR"
chmod 700 "$DIR"

stamp=$(date -u +%Y%m%dT%H%M%SZ)
out="$DIR/goatcounter-$stamp.sqlite3"
runuser -u goatcounter -- sqlite3 "$DB" ".backup '$out'"
[ "$(sqlite3 -readonly "$out" 'PRAGMA integrity_check')" = ok ] || {
    echo "goatcounter: snapshot failed its integrity check"; exit 1; }

hits=$(sqlite3 -readonly "$out" 'SELECT count(*) FROM hits')
[ "$hits" = 0 ] || {
    echo "goatcounter: the hits table has $hits rows: individual page views are being stored (D60)"
    exit 1; }

# Keep the newest 14 local snapshots.
ls -1t "$DIR"/goatcounter-*.sqlite3 | tail -n +15 | while read -r old; do rm -f -- "$old"; done

rclone copy "$DIR" "$REMOTE"
rclone delete --min-age 30d "$REMOTE"

d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
latest=$(rclone lsf "$REMOTE" | grep '^goatcounter-.*\.sqlite3$' | sort | tail -n 1)
[ -n "$latest" ] || { echo "goatcounter: no off-site copy found"; exit 1; }
rclone copyto "$REMOTE/$latest" "$d/restore.sqlite3"
[ "$(sqlite3 -readonly "$d/restore.sqlite3" 'PRAGMA integrity_check')" = ok ] || {
    echo "goatcounter: the restored copy failed its integrity check"; exit 1; }
echo "goatcounter: backed up and restore-checked ($latest)"
