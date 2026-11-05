#!/usr/bin/env bash
# Validates and publishes the UNSIGNED macOS testing builds produced by
# scripts/desktop-build-macos-linux.sh to the live public downloads
# directory, under the FIXED testing-only filenames the website/web-app
# download configs already reference:
#   BlissWork-mac-arm64-unsigned-test.zip
#   BlissWork-mac-x64-unsigned-test.zip
#
# This is completely separate from, and never touches, the signed production
# .dmg pipeline (apps/desktop/build/notarize.cjs, MAC_NOTARIZE_REQUIRED,
# .github/workflows/release.yml) or any other file in the downloads
# directory (installers, blockmaps, latest*.yml, SHA256SUMS.txt).
#
# Usage:
#   bash scripts/publish-macos-testing-builds.sh
#
# Env overrides (for independent testing against a scratch build/dest dir —
# see the test cases driven against a throwaway directory before this is
# ever pointed at the real one):
#   BUILD_DIR - where desktop-build-macos-linux.sh wrote its output
#               (default: <repo>/release-macos-linux-build)
#   DEST      - the live public downloads directory to publish into
#               (default: /home/ubuntu/BlissWork/downloads)
#
# Both-or-neither: every validation check below runs for BOTH architectures
# before a single byte is written into DEST. Both replacement files are then
# staged fully (copied + permissioned) under temp names in DEST before either
# is renamed into its public, live-served name. If any check or staging step
# fails for either architecture, nothing in DEST changes.
set -Eeuo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
REPO_ROOT="$(pwd)"

BUILD_DIR="${BUILD_DIR:-$REPO_ROOT/release-macos-linux-build}"
DEST="${DEST:-/home/ubuntu/BlissWork/downloads}"

fail() { echo "✗ $*" >&2; exit 1; }

command -v unzip >/dev/null 2>&1 || fail "unzip is required but not found on PATH"
command -v node >/dev/null 2>&1 || fail "node is required but not found on PATH"

# Expected bundle id/version come from the desktop package.json — the same
# source of truth electron-builder itself used to produce the artifact — so
# this never drifts into a second hardcoded copy of those values.
EXPECTED_APP_ID="$(node -e "console.log(require('$REPO_ROOT/apps/desktop/package.json').build.appId)")"
EXPECTED_VERSION="$(node -e "console.log(require('$REPO_ROOT/apps/desktop/package.json').version)")"

ARCHS=(arm64 x64)
declare -A SRC_ZIP PUBLISHED_NAME SHA256 SIZE

echo "▶ [validate] unsigned macOS testing builds"
echo "  build dir: $BUILD_DIR"
echo "  expected appId: $EXPECTED_APP_ID  version: $EXPECTED_VERSION"
echo

# Reads a top-level <key>$2</key><string>...</string> pair straight out of
# the zip's Info.plist without extracting the whole archive to disk.
plist_value() { # $1=zip path  $2=plist key
  unzip -p "$1" 'BlissWork.app/Contents/Info.plist' 2>/dev/null \
    | sed -n "/<key>$2<\/key>/{n;s/.*<string>\(.*\)<\/string>.*/\1/p}" | head -1
}

for arch in "${ARCHS[@]}"; do
  zip="$BUILD_DIR/mac-${arch}/BlissWork-mac-${arch}.zip"
  SRC_ZIP[$arch]="$zip"
  PUBLISHED_NAME[$arch]="BlissWork-mac-${arch}-unsigned-test.zip"

  [ -f "$zip" ] || fail "[$arch] missing build artifact: $zip (did the build stage fail or skip this arch?)"
  size=$(stat -c%s "$zip")
  [ "$size" -gt 0 ] || fail "[$arch] build artifact is empty: $zip"
  SIZE[$arch]=$size

  unzip -t "$zip" >/dev/null 2>&1 || fail "[$arch] zip integrity check failed (unzip -t): $zip"

  # Deliberately not `grep -q`: -q exits the instant it finds a match, which
  # closes its end of the pipe while `unzip -l` is still writing the rest of
  # a multi-thousand-entry listing — unzip then dies of SIGPIPE, and under
  # `pipefail` that failure (not grep's success) becomes this line's exit
  # status. Redirecting plain `grep` to /dev/null lets it drain all of
  # unzip's output instead, so the pipe is never closed early.
  unzip -l "$zip" | grep 'BlissWork\.app/Contents/MacOS/BlissWork$' >/dev/null \
    || fail "[$arch] BlissWork.app bundle (Contents/MacOS/BlissWork) not found inside $zip"

  app_id=$(plist_value "$zip" CFBundleIdentifier)
  [ "$app_id" = "$EXPECTED_APP_ID" ] \
    || fail "[$arch] bundle id is '$app_id', expected '$EXPECTED_APP_ID'"

  app_version=$(plist_value "$zip" CFBundleShortVersionString)
  [ "$app_version" = "$EXPECTED_VERSION" ] \
    || fail "[$arch] bundle version is '$app_version', expected '$EXPECTED_VERSION'"

  SHA256[$arch]=$(sha256sum "$zip" | cut -d' ' -f1)

  printf '  ✓ [%s] %s — %s bytes, appId=%s version=%s, sha256=%s\n' \
    "$arch" "$(basename "$zip")" "${SIZE[$arch]}" "$app_id" "$app_version" "${SHA256[$arch]}"
done

echo
echo "▶ [publish] staging both architectures into $DEST"

[ -d "$DEST" ] || fail "destination directory does not exist: $DEST"
[ -w "$DEST" ] || fail "destination directory is not writable: $DEST (permission issue — check \`ls -l $DEST\`)"

declare -A TMP_PATH
cleanup_tmp() {
  for arch in "${ARCHS[@]}"; do
    [ -n "${TMP_PATH[$arch]:-}" ] && rm -f -- "${TMP_PATH[$arch]}" 2>/dev/null || true
  done
}
trap cleanup_tmp ERR

# Stage 1: copy BOTH into temp files in the SAME destination directory/
# filesystem first. Neither live filename changes during this loop.
for arch in "${ARCHS[@]}"; do
  name="${PUBLISHED_NAME[$arch]}"
  tmp=$(mktemp "$DEST/.${name}.tmp.XXXXXX") || fail "[$arch] could not create a temp file in $DEST"
  TMP_PATH[$arch]="$tmp"

  cp -f -- "${SRC_ZIP[$arch]}" "$tmp" || fail "[$arch] failed to stage $name into $DEST"
  chmod 644 "$tmp" || fail "[$arch] failed to set public (644) permissions on staged $name"

  staged_sha256=$(sha256sum "$tmp" | cut -d' ' -f1)
  [ "$staged_sha256" = "${SHA256[$arch]}" ] \
    || fail "[$arch] staged copy checksum mismatch — refusing to publish a corrupted copy"
done

# Stage 2: only now that both are fully staged and verified, rename each
# into its live, public filename. Each mv is a single atomic rename(2) on the
# same filesystem — no partially-written bytes are ever exposed at the public
# path.
for arch in "${ARCHS[@]}"; do
  name="${PUBLISHED_NAME[$arch]}"
  mv -f -- "${TMP_PATH[$arch]}" "$DEST/$name" || fail "[$arch] failed to atomically publish $name"
  unset 'TMP_PATH[$arch]'
  echo "  ✓ [$arch] published $DEST/$name"
done

trap - ERR

echo
echo "▶ published artifacts:"
for arch in "${ARCHS[@]}"; do
  printf '  %-42s %12s bytes  sha256 %s\n' "${PUBLISHED_NAME[$arch]}" "${SIZE[$arch]}" "${SHA256[$arch]}"
done
