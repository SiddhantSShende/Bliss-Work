#!/usr/bin/env bash
# Runs INSIDE the pinned electronuserland/builder:wine container (invoked by
# `make desktop-release-local` via scripts/setup-desktop-build-env.sh's image).
# This is the body of the old, pre-2026-10-30 desktop-builder pipeline that
# produced every working release through 0.3.24 — reproduced here so that
# `desktop-release-local` matches that known-good build environment on ANY
# host (VPS or VM), not whatever Wine/Node happens to be apt-installed there.
#
#   Linux  → AppImage + deb, native.
#   Windows→ nsis .exe, built under Wine. Unsigned: signing needs the SSL.com
#            eSigner credentials, and an unsigned .exe still installs, it just
#            shows a SmartScreen warning.
#   macOS  → NOT possible here. Apple requires a .dmg to be produced and
#            signed on macOS. Its feed is left untouched.
#
# DESKTOP_PUBLISH=0 (make desktop-build-local) runs the identical build and
# every validation but stops before publishing; nothing in $DOWNLOADS changes.
set -Eeuo pipefail

DOWNLOADS="${DOWNLOADS:-/downloads}"
BACKUP_DIR="${BACKUP_DIR:-/downloads-backup}"
: "${BACKUP_RETENTION:?set BACKUP_RETENTION to the number of publish backups to retain}"
[[ "$BACKUP_RETENTION" =~ ^[1-9][0-9]*$ ]] || {
  echo "BACKUP_RETENTION must be a positive integer" >&2
  exit 1
}

VER="$(node scripts/next-desktop-version.mjs "$DOWNLOADS")"
echo "▶ building desktop $VER (linux + windows/wine) inside electronuserland/builder:wine"

npm ci

for target in "win32_x64 4d5a" "linux_x64 7f454c46"; do
  read -r plat magic <<<"$target"
  node_file="node_modules/koffi/build/koffi/${plat}/koffi.node"
  [ -f "$node_file" ] || { echo "✗ $node_file missing after npm ci" >&2; exit 1; }
  magic_bytes=$(( ${#magic} / 2 ))
  got="$(head -c "$magic_bytes" "$node_file" | od -An -tx1 | tr -d ' \n')"
  [ "$got" = "$magic" ] || {
    echo "✗ $node_file has magic bytes $got, expected $magic (wrong-platform binary)" >&2
    exit 1
  }
  echo "  ✓ koffi/${plat}/koffi.node verified ($magic)"
done

# Build-time only, restored at the end — see make desktop-release-local's own
# comment history for why (a committed version bump is a source change a
# build must never leave behind, and git checkout can't be used against a
# bind-mounted repo owned by another uid — "dubious ownership").
PKG=apps/desktop/package.json
LOCK=package-lock.json
PKG_SNAPSHOT="$(mktemp)"
LOCK_SNAPSHOT="$(mktemp)"
cp "$PKG" "$PKG_SNAPSHOT"
cp "$LOCK" "$LOCK_SNAPSHOT"
cleanup() {
  cp "$PKG_SNAPSHOT" "$PKG"
  cp "$LOCK_SNAPSHOT" "$LOCK"
  rm -f "$PKG_SNAPSHOT" "$LOCK_SNAPSHOT"
  # This container runs as root; hand what it wrote into the bind-mounted repo
  # back to the invoking user, or later host-side npm/builds hit root-owned trees.
  if [ -n "${HOST_UID:-}" ]; then
    chown -R "$HOST_UID:${HOST_GID:-$HOST_UID}" apps/desktop/release apps/desktop/out \
      apps/*/node_modules packages/*/node_modules services/*/node_modules 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

node scripts/set-desktop-version.mjs "$VER"

npm run build -w @taskboard/desktop
( cd apps/desktop && npx --no-install electron-builder --linux --win --publish never )

# The Windows exe is the artifact the fuse regression hit, and the fuse check
# below passes on whichever platforms it finds — so a missing Windows build
# must fail here rather than let a Linux-only result read as green.
[ -f apps/desktop/release/win-unpacked/BlissWork.exe ] || {
  echo "✗ apps/desktop/release/win-unpacked/BlissWork.exe missing — Windows build did not complete" >&2
  exit 1
}

node scripts/check-release-artifacts.mjs apps/desktop/release
node scripts/check-packaged-fuses.mjs apps/desktop/release
node scripts/check-packaged-renderer.mjs apps/desktop/release

echo "▶ installer sha256:"
( cd apps/desktop/release && sha256sum BlissWork-windows-x64.exe BlissWork-linux-x64.AppImage BlissWork-linux-x64.deb )

if [ "${DESKTOP_PUBLISH:-1}" = "0" ]; then
  echo "▶ desktop $VER built and validated; NOT published (DESKTOP_PUBLISH=0). Output: apps/desktop/release"
  exit 0
fi

DEST="$DOWNLOADS" BACKUP="$BACKUP_DIR" bash scripts/publish-desktop.sh apps/desktop/release

echo "▶ desktop $VER published to $DOWNLOADS"
