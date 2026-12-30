#!/usr/bin/env bash
# Builds, signs, notarizes and (unless DESKTOP_PUBLISH=0) publishes the real
# macOS arm64 release — run on a REAL Apple Silicon Mac, with no GitHub
# Actions and no VPS build step involved. This is the macOS analogue of
# scripts/desktop-build-in-container.sh (invoked by `make desktop-release-local`
# for Windows/Linux): same version-resolution, same build→verify→checksum→
# publish shape, same `scripts/publish-desktop.sh` at the end — just native
# instead of containerized, because there is no cross-compiling a signed,
# notarized macOS app from Linux (see docs/macos/MACOS_LINUX_APP_PACKAGING.md;
# that doc's UNSIGNED Linux cross-build, `desktop-release-macos` in the
# Makefile, is a different, non-production path and is untouched by this).
#
# Credentials (never read from a file in this repo, never printed):
#   MAC_CSC_LINK                 – base64 of your Developer ID Application .p12
#   MAC_CSC_KEY_PASSWORD          – that .p12's password
#   APPLE_ID                     – your Apple Developer account email
#   APPLE_APP_SPECIFIC_PASSWORD  – app-specific password (appleid.apple.com)
#   APPLE_TEAM_ID                – your 10-char Developer Team ID
# Same five variables `.github/workflows/release-macos.yml` reads from
# repository secrets — one signing identity, used the same way everywhere,
# never a separate Keychain-auto-discovery path (apps/desktop/build/
# notarize.cjs hard-requires all five once MAC_NOTARIZE_REQUIRED=true, and
# that file is shared with CI — not touched here).
#
# Publishing target: $DOWNLOADS (default /home/ubuntu/BlissWork/downloads).
# That path lives on the VPS, not on this Mac, so it must already be reachable
# as a real local path when this script runs — e.g. the VPS's downloads/ dir
# mounted over sshfs. See docs/DESKTOP_RELEASE.md "macOS — local Mac release"
# for the one-time mount setup. This script only ever reuses
# scripts/publish-desktop.sh unmodified against that path; it does not
# implement its own publish/transport.
set -Eeuo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "✗ This releases the signed, notarized macOS build and must run ON a real Mac." >&2
  echo "  Host is $(uname -s), not Darwin. Nothing was built, signed or published." >&2
  echo "  Windows and Linux releases are unaffected: they still use" >&2
  echo "  'make desktop-release-local' on the Linux VPS, as before." >&2
  exit 1
fi
if [[ "$(uname -m)" != "arm64" ]]; then
  echo "✗ This builds the Apple Silicon (arm64) release and must run on arm64 hardware." >&2
  echo "  Host arch is $(uname -m)." >&2
  exit 1
fi

DOWNLOADS="${DEST:-/home/ubuntu/BlissWork/downloads}"
BACKUP_DIR="${BACKUP:-/home/ubuntu/BlissWork/downloads-backup}"
: "${BACKUP_RETENTION:?set BACKUP_RETENTION to the number of publish backups to retain}"
[[ "$BACKUP_RETENTION" =~ ^[1-9][0-9]*$ ]] || {
  echo "BACKUP_RETENTION must be a positive integer" >&2
  exit 1
}
[ -d "$DOWNLOADS" ] || {
  echo "✗ $DOWNLOADS not found. Mount the VPS downloads directory at that path first" >&2
  echo "  (see docs/DESKTOP_RELEASE.md), or set DEST=<mounted-path>." >&2
  exit 1
}

# ── sshfs/network-mount health check ─────────────────────────────────────────
# A dead or frozen sshfs connection is NOT reliably reported by a plain `[ -d ]`
# test: a crashed sshfs client unmounts the FUSE filesystem, and the mountpoint
# silently reverts to being an ordinary (empty) LOCAL directory — `[ -d ]` still
# passes, and every later write would then "succeed" straight to local disk on
# this Mac, never reaching the real download host, while reporting success.
# Verified for real against a loopback sshfs mount: killing the underlying ssh
# process made `mount`/`df` on the mountpoint instantly show the local root
# filesystem instead of the remote one, and plain writes against it "succeeded"
# with no error. So: (1) require the mount to still be LISTED as a remote
# filesystem, and (2) do a real write/read/delete round trip, not just a stat.
#
# A FROZEN (not dead) connection is a separate, harder case: a filesystem call
# against it can enter an uninterruptible kernel wait that `timeout` cannot
# reliably cut short (also verified for real — a SIGSTOPped ssh connection kept
# a `timeout`-wrapped `[ -d ]` blocked for minutes, well past the timeout given).
# Configuring the sshfs mount itself with `-o ServerAliveInterval=`,
# `ServerAliveCountMax=` (see docs/DESKTOP_RELEASE.md) is what actually bounds
# that case, by making the ssh client itself give up and the mount drop into
# the dead-mount case above — the `timeout` below is defense in depth on top of
# that, not a substitute for it.
MOUNT_CHECK_TIMEOUT="${MOUNT_CHECK_TIMEOUT:-25}"

probe_downloads_mount() {
  local label="$1"
  echo "▶ verifying $DOWNLOADS is really the live remote mount ($label)..."

  if [ "${ALLOW_LOCAL_DEST_FOR_TESTING:-}" != "1" ]; then
    if ! mount | grep -F " on $(cd "$DOWNLOADS" && pwd) " | grep -qiE 'fuse|sshfs|nfs|smb|cifs'; then
      echo "✗ $DOWNLOADS is not listed as a mounted remote filesystem (checked \`mount\`)." >&2
      echo "  This is the exact failure mode where a dead sshfs connection makes the" >&2
      echo "  mountpoint silently look like an ordinary local directory. Nothing was" >&2
      echo "  published. Remount it (see docs/DESKTOP_RELEASE.md) and re-run." >&2
      echo "  (Testing against a genuinely local scratch DEST? Set" >&2
      echo "  ALLOW_LOCAL_DEST_FOR_TESTING=1 to skip this check.)" >&2
      exit 1
    fi
  fi

  local probe="$DOWNLOADS/.release-probe.$$.$RANDOM"
  local payload stamp
  stamp="$(date +%s)"
  payload="probe-$$-$RANDOM-${stamp}"
  if ! timeout "$MOUNT_CHECK_TIMEOUT" bash -c "printf '%s' '$payload' > '$probe'" 2>/dev/null; then
    ( timeout 5 rm -f "$probe" 2>/dev/null & )
    echo "✗ write probe to $DOWNLOADS timed out or failed ($label)." >&2
    echo "  The mount may be frozen rather than cleanly disconnected (timeout cannot" >&2
    echo "  always interrupt a stuck filesystem call on a frozen connection) — you may" >&2
    echo "  need to force-unmount and remount it by hand. Nothing was published." >&2
    exit 1
  fi
  local got=""
  got="$(timeout "$MOUNT_CHECK_TIMEOUT" cat "$probe" 2>/dev/null || true)"
  timeout "$MOUNT_CHECK_TIMEOUT" rm -f "$probe" 2>/dev/null || true
  if [ "$got" != "$payload" ]; then
    echo "✗ write/read probe on $DOWNLOADS did not round-trip correctly ($label)." >&2
    echo "  Nothing was published. The mount is unreliable — remount and re-run." >&2
    exit 1
  fi
  echo "✓ $DOWNLOADS verified live and writable ($label)"
}

probe_downloads_mount "preflight"

missing=""
for v in MAC_CSC_LINK MAC_CSC_KEY_PASSWORD APPLE_ID APPLE_APP_SPECIFIC_PASSWORD APPLE_TEAM_ID; do
  [ -n "${!v:-}" ] || missing="$missing $v"
done
if [ -n "$missing" ]; then
  echo "✗ Missing required local credential(s):$missing" >&2
  echo "  A real release must be signed and notarized — see this script's header comment." >&2
  exit 1
fi

# ── Apple credential validation ──────────────────────────────────────────────
# Catches a typo'd secret BEFORE the several-minutes-long build/sign/notarize
# run, instead of failing deep inside electron-builder/notarize.cjs. Values are
# never printed or logged — only derived facts (team ID shape, certificate
# type, whether it matches) are. Decoded key material is written to a 600
# temp file and removed immediately after use, on every exit path.
validate_apple_credentials() {
  echo "▶ validating Apple signing credentials locally (values are never printed)..."

  if ! [[ "$APPLE_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]]; then
    echo "✗ APPLE_TEAM_ID must be exactly 10 uppercase alphanumeric characters." >&2
    exit 1
  fi

  local p12
  p12="$(mktemp)"
  chmod 600 "$p12"
  if ! printf '%s' "$MAC_CSC_LINK" | base64 -d > "$p12" 2>/dev/null || [ ! -s "$p12" ]; then
    rm -f "$p12"
    echo "✗ MAC_CSC_LINK is not valid non-empty base64." >&2
    exit 1
  fi
  # PKCS#12 is DER-encoded: it must start with an ASN.1 SEQUENCE tag (0x30).
  if [ "$(head -c1 "$p12" | od -An -tx1 | tr -d ' \n')" != "30" ]; then
    rm -f "$p12"
    echo "✗ MAC_CSC_LINK does not decode to a PKCS#12 (.p12) file." >&2
    exit 1
  fi

  # Apple/Keychain-exported .p12 files use legacy RC2/3DES encryption that
  # OpenSSL 3.x's default providers refuse to read without -legacy (verified:
  # a Keychain-style p12 fails with "unsupported RC2-40-CBC" otherwise, even
  # with the correct password) — try -legacy first, then plain, rather than
  # assume one or the other.
  local subject=""
  for legacy_flag in "-legacy" ""; do
    if subject="$(openssl pkcs12 -in "$p12" $legacy_flag -passin "pass:$MAC_CSC_KEY_PASSWORD" -nokeys -clcerts 2>/dev/null | openssl x509 -noout -subject 2>/dev/null)" && [ -n "$subject" ]; then
      break
    fi
    subject=""
  done
  rm -f "$p12"

  if [ -z "$subject" ]; then
    echo "✗ could not read a certificate out of MAC_CSC_LINK with the given MAC_CSC_KEY_PASSWORD" >&2
    echo "  (wrong password, or not a valid PKCS#12 — credential VALUES are never shown)." >&2
    exit 1
  fi
  case "$subject" in
    *"Developer ID Application"*) ;;
    *)
      echo "✗ the certificate is not a 'Developer ID Application' certificate." >&2
      exit 1
      ;;
  esac
  case "$subject" in
    *"OU=$APPLE_TEAM_ID"*) ;;
    *)
      echo "✗ the certificate's team (OU) does not match APPLE_TEAM_ID=$APPLE_TEAM_ID." >&2
      exit 1
      ;;
  esac

  echo "✓ MAC_CSC_LINK/MAC_CSC_KEY_PASSWORD decode to a Developer ID Application certificate for team $APPLE_TEAM_ID"
}

validate_apple_credentials

VER="${DESKTOP_VERSION:-$(node scripts/next-desktop-version.mjs "$DOWNLOADS")}"
echo "▶ building macOS arm64 $VER natively (signed + notarized) on $(sw_vers -productVersion 2>/dev/null || echo "this Mac")"

npm ci

# Build-time only, restored at the end — same reasoning as
# desktop-build-in-container.sh: a version-bump commit must never leave the
# working tree, and this repo may be a normal (non-root-owned) checkout here.
#
# Snapshots are fixed sidecar files next to the originals (not mktemp'd into
# /tmp) so a non-graceful kill (SIGKILL, power loss, Mac crash during the long
# notarization wait — the EXIT/INT/TERM trap below cannot catch any of those)
# leaves discoverable evidence instead of an untraceable /tmp leftover. A
# PRE-EXISTING sidecar means a previous run died before cleaning up: refuse to
# guess and overwrite it blindly (that could itself be stale), and never touch
# any OTHER uncommitted change in the tree — only ever these two known files.
PKG=apps/desktop/package.json
LOCK=package-lock.json
PKG_SNAPSHOT="${PKG}.release-local.bak"
LOCK_SNAPSHOT="${LOCK}.release-local.bak"
if [ -e "$PKG_SNAPSHOT" ] || [ -e "$LOCK_SNAPSHOT" ]; then
  echo "✗ found a leftover snapshot from a previous run that did not clean up:" >&2
  [ -e "$PKG_SNAPSHOT" ] && echo "    $PKG_SNAPSHOT" >&2
  [ -e "$LOCK_SNAPSHOT" ] && echo "    $LOCK_SNAPSHOT" >&2
  echo "  That run was likely killed (SIGKILL/crash) before it could restore" >&2
  echo "  $PKG and $LOCK. Inspect both pairs, then either:" >&2
  echo "    cp $PKG_SNAPSHOT $PKG && cp $LOCK_SNAPSHOT $LOCK   # restore the pre-run state" >&2
  echo "  and remove the .bak files once you've confirmed the restore, before retrying." >&2
  echo "  Nothing was built or published by this run." >&2
  exit 1
fi
cp "$PKG" "$PKG_SNAPSHOT"
cp "$LOCK" "$LOCK_SNAPSHOT"
cleanup() {
  local exit_code=$?
  # Trapping INT/TERM explicitly overrides their default "terminate the
  # script" behavior — bash just runs the handler and then resumes the
  # script where it left off. Verified: without this, Ctrl-C during a real
  # run restored the files but then kept building anyway. Clear the trap
  # first (so EXIT doesn't re-run this a second time once we exit below) and
  # exit explicitly so an interrupt actually stops the release.
  trap - EXIT INT TERM
  cp "$PKG_SNAPSHOT" "$PKG"
  cp "$LOCK_SNAPSHOT" "$LOCK"
  rm -f "$PKG_SNAPSHOT" "$LOCK_SNAPSHOT"
  exit "$exit_code"
}
trap cleanup EXIT INT TERM

node scripts/set-desktop-version.mjs "$VER"

npm run build -w @taskboard/desktop
(
  cd apps/desktop
  export CSC_IDENTITY_AUTO_DISCOVERY=true
  export MAC_NOTARIZE_REQUIRED=true
  npx --no-install electron-builder --config electron-builder.mac-arm64.cjs --mac --publish never
)

node scripts/check-release-artifacts.mjs apps/desktop/release
node scripts/verify-macos-release.mjs apps/desktop/release --mode release --version "$VER"

echo "▶ installer sha256:"
( cd apps/desktop/release && shasum -a 256 BlissWork-mac-arm64.dmg BlissWork-mac-arm64.zip )

if [ "${DESKTOP_PUBLISH:-1}" = "0" ]; then
  echo "▶ macOS $VER built, signed, notarized and verified; NOT published (DESKTOP_PUBLISH=0). Output: apps/desktop/release"
  exit 0
fi

# Re-probe immediately before publishing: the build+sign+notarize above can
# take several minutes, long enough for the mount to have died or frozen
# since the preflight check at the top of this script.
probe_downloads_mount "pre-publish"

DEST="$DOWNLOADS" BACKUP="$BACKUP_DIR" bash scripts/publish-desktop.sh apps/desktop/release

echo "▶ macOS $VER published to $DOWNLOADS"
