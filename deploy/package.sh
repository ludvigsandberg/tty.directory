#!/usr/bin/env bash
# Packages a release: package.sh <binary> <version> <arch> <out-dir>
# Makes <out-dir>/ttyd-<version>-<arch>-linux.tar.gz (the binary, deploy/, seed/sample.csv)
# and its .sha256. Run by .github/workflows/release.yml from the repository root.
set -euo pipefail

bin=$1 version=$2 arch=$3 out=$4
name="ttyd-$version-$arch-linux"

# The binary must not need a newer glibc than the oldest supported server has.
max=${MAX_GLIBC:-2.35}
need=$(grep -aoE 'GLIBC_[0-9]+\.[0-9]+' "$bin" | sed 's/GLIBC_//' | sort -uV | tail -1)
if [ "$(printf '%s\n%s\n' "$need" "$max" | sort -V | tail -1)" != "$max" ]; then
  echo "the binary needs glibc $need, newer than the allowed $max" >&2
  exit 1
fi
echo "needs glibc $need (allowed: $max)"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$name/seed" "$out"
install -m 755 "$bin" "$work/$name/ttyd"
cp -r deploy "$work/$name/deploy"
rm -rf "$work/$name/deploy/tests"
chmod 755 "$work/$name"/deploy/*.sh
cp seed/sample.csv "$work/$name/seed/sample.csv"
tar -C "$work" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256" && cat "$name.tar.gz.sha256")
