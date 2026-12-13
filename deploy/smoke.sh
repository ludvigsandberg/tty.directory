#!/usr/bin/env bash
# Starts a built ttyd on local ports and checks that it works: smoke.sh <binary>
# Covers what can break per architecture: SQLite (init, queries), ring (the SSH handshake),
# and the three listeners. Everything lives in a temp directory.
set -euo pipefail

bin=$(realpath "$1")
dir=$(mktemp -d)
pid=""
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true; rm -rf "$dir"' EXIT
cd "$dir"
export TTYD_ENV=dev TTYD_PROBES=off TTYD_DB_PATH="$dir/t.sqlite" TTYD_SSH_HOST_KEY="$dir/key" \
  TTYD_HTTP_ADDR=127.0.0.1:18080 TTYD_SSH_ADDR=127.0.0.1:12222 TTYD_TELNET_ADDR=127.0.0.1:12323
"$bin" --version
"$bin" init
"$bin" serve 2> serve.log &
pid=$!
for _ in $(seq 1 30); do
  curl -fsS http://127.0.0.1:18080/healthz 2>/dev/null && break
  sleep 0.5
done
curl -fsS http://127.0.0.1:18080/healthz >/dev/null || { cat serve.log; exit 1; }
curl -fsS http://127.0.0.1:18080/ | grep -q '<h1\|class="lede"' || { echo "no home page"; exit 1; }
ssh-keyscan -t ed25519 -p 12222 127.0.0.1 2>/dev/null | grep -q ssh-ed25519 || { echo "no SSH handshake"; exit 1; }
(exec 3<>/dev/tcp/127.0.0.1/12323 && timeout 5 head -c 3 <&3 | grep -q .) || { echo "no telnet greeting"; exit 1; }
echo "smoke test passed"
