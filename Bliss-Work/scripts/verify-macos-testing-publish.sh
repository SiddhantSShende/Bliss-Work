#!/usr/bin/env bash
# Read-only check that both public macOS testing-build URLs, on BOTH
# download domains, actually serve the bytes that were just published to
# DEST. Changes nothing, publishes nothing. Mirrors the existing
# verify-published-desktop.sh convention for the signed production feed.
#
#   bash scripts/verify-macos-testing-publish.sh
#
# Env overrides:
#   DEST    - local directory holding the just-published files, used as the
#             source of truth to compare the live bytes against
#             (default: /home/ubuntu/BlissWork/downloads)
#   DOMAINS - space-separated list of public domains to check
#             (default: "blissworknetwork.com app.blissworknetwork.com communication.rnrtechs.com")
#
# For each domain x architecture this fetches the live file into a scratch
# dir, then checks: HTTP success, non-zero/consistent Content-Length, a
# zip-ish content-type, and a sha256 match against the local DEST copy.
set -Eeuo pipefail

DEST="${DEST:-/home/ubuntu/BlissWork/downloads}"
DOMAINS="${DOMAINS:-blissworknetwork.com app.blissworknetwork.com communication.rnrtechs.com}"

ARCHS=(arm64 x64)
declare -A PUBLISHED_NAME=(
  [arm64]="BlissWork-mac-arm64-unsigned-test.zip"
  [x64]="BlissWork-mac-x64-unsigned-test.zip"
)

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
fail_count=0
ok()  { printf '  ✓ %s\n' "$*"; }
bad() { printf '  ✗ %s\n' "$*" >&2; fail_count=$((fail_count + 1)); }

for domain in $DOMAINS; do
  for arch in "${ARCHS[@]}"; do
    name="${PUBLISHED_NAME[$arch]}"
    local_file="$DEST/$name"
    url="https://$domain/downloads/$name"

    if [ ! -f "$local_file" ]; then
      bad "$domain [$arch]: no local published copy at $local_file to compare against"
      continue
    fi
    local_size=$(stat -c%s "$local_file")
    local_sha256=$(sha256sum "$local_file" | cut -d' ' -f1)

    out="$work/${domain}-${arch}.zip"
    headers="$work/${domain}-${arch}.headers"
    http_code=$(curl -fsS --max-time 120 -D "$headers" -o "$out" -w '%{http_code}' "$url") || {
      bad "$domain [$arch]: request to $url failed"
      continue
    }
    [ "$http_code" = "200" ] || { bad "$domain [$arch]: HTTP $http_code from $url"; continue; }

    content_type=$(grep -i '^content-type:' "$headers" | tail -1 | cut -d' ' -f2- | tr -d '\r\n')
    case "$content_type" in
      *zip*|application/octet-stream) : ;;
      *) bad "$domain [$arch]: unexpected content-type '$content_type' from $url" ;;
    esac

    served_size=$(stat -c%s "$out")
    [ "$served_size" -gt 0 ] || { bad "$domain [$arch]: served file is empty"; continue; }
    [ "$served_size" = "$local_size" ] \
      || { bad "$domain [$arch]: served size $served_size != local size $local_size"; continue; }

    served_sha256=$(sha256sum "$out" | cut -d' ' -f1)
    if [ "$served_sha256" = "$local_sha256" ]; then
      ok "$domain [$arch]: verified — HTTP 200, $served_size bytes, sha256 $served_sha256"
    else
      bad "$domain [$arch]: sha256 mismatch — served $served_sha256, expected $local_sha256 (possible stale cache)"
    fi
  done
done

echo
if [ "$fail_count" -eq 0 ]; then
  echo "PASS: both macOS testing builds verified live on every domain."
else
  echo "FAIL: $fail_count check(s) failed." >&2
  exit 1
fi
