#!/usr/bin/env bash
# Read-only check that what the PUBLIC download URL serves is a coherent,
# intact desktop release. Changes nothing, publishes nothing.
#
#   DESKTOP_VERSION=0.3.28 make desktop-verify-published
#
# Checks (any failure exits non-zero):
#   * latest.yml and latest-linux.yml, fetched over HTTPS, both carry the expected
#     version (DESKTOP_VERSION, or whatever the on-disk latest.yml says)
#   * the public latest.yml equals the on-disk one
#   * the public Windows installer is a PE file whose sha512 matches latest.yml,
#     whose sha256 matches the public SHA256SUMS.txt, and which is byte-identical
#     to the file in $DEST
set -Eeuo pipefail

BASE_URL="${BASE_URL:-https://communication.rnrtechs.com/downloads}"
DEST="${DEST:-/home/ubuntu/BlissWork/downloads}"
EXE="BlissWork-windows-x64.exe"

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
fail=0
ok()  { printf '  ✓ %s\n' "$*"; }
bad() { printf '  ✗ %s\n' "$*" >&2; fail=1; }
top() { sed -nE "s/^$2:[[:space:]]*['\"]?([^'\"]+)['\"]?[[:space:]]*\$/\1/p" "$1" | head -1; }

for f in latest.yml latest-linux.yml SHA256SUMS.txt; do
  curl -fsS --max-time 30 -o "$work/$f" "$BASE_URL/$f" || { bad "$BASE_URL/$f not retrievable"; exit 1; }
done

disk_ver="$(top "$DEST/latest.yml" version)"
want="${DESKTOP_VERSION:-$disk_ver}"
echo "Verifying $BASE_URL — expecting version $want"

for f in latest.yml latest-linux.yml; do
  got="$(top "$work/$f" version)"
  [ "$got" = "$want" ] && ok "public $f is $got" || bad "public $f is '$got', expected $want"
done
cmp -s "$work/latest.yml" "$DEST/latest.yml" && ok "public latest.yml == $DEST/latest.yml" \
  || bad "public latest.yml differs from $DEST/latest.yml"

[ "$(top "$work/latest.yml" path)" = "$EXE" ] && ok "latest.yml path is $EXE" || bad "latest.yml path is not $EXE"
want512="$(top "$work/latest.yml" sha512)"

curl -fsS --max-time 600 -o "$work/$EXE" "$BASE_URL/$EXE" || { bad "$EXE download failed"; exit 1; }
size="$(stat -c%s "$work/$EXE")"
[ "$(head -c2 "$work/$EXE")" = "MZ" ] && [ "$size" -gt $((5*1024*1024)) ] \
  && ok "$EXE is a PE file, $size bytes" || bad "$EXE is not a plausible PE installer ($size bytes)"

got512="$(openssl dgst -sha512 -binary "$work/$EXE" | base64 -w0)"
[ "$got512" = "$want512" ] && ok "sha512 matches latest.yml" || bad "sha512 mismatch: served $got512, manifest $want512"

got256="$(sha256sum "$work/$EXE" | cut -d' ' -f1)"
sums256="$(awk -v f="$EXE" '$2==f {print $1}' "$work/SHA256SUMS.txt")"
[ "$got256" = "$sums256" ] && ok "sha256 matches public SHA256SUMS.txt" || bad "sha256 mismatch: served $got256, SHA256SUMS.txt '$sums256'"

if [ -f "$DEST/$EXE" ]; then
  cmp -s "$work/$EXE" "$DEST/$EXE" && ok "served bytes identical to $DEST/$EXE" || bad "served bytes differ from $DEST/$EXE"
fi

echo "  installer sha256: $got256"
[ "$fail" = 0 ] && echo "PASS: $want is live and intact." || { echo "FAIL" >&2; exit 1; }
