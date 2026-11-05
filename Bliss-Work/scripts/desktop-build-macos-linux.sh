#!/usr/bin/env bash
# Builds UNSIGNED macOS .app + .zip packages for BlissWork desktop, from this
# Linux host, inside the same pinned electronuserland/builder image the
# proven Windows/Linux cross-build already uses (see
# scripts/desktop-build-in-container.sh and Makefile's desktop-build-local).
#
# This is dev/smoke-test packaging ONLY:
#   - No code signing (CSC_IDENTITY_AUTO_DISCOVERY=false, no CSC_LINK/
#     MAC_CSC_* set).
#   - No notarization (MAC_NOTARIZE_REQUIRED is left unset, so
#     build/notarize.cjs's existing graceful-skip path runs unchanged —
#     this script never sets or touches that variable).
#   - No DMG. DMG packaging on Linux is rejected: electron-builder's default
#     DMG path shells out to macOS-only `sips`, and even routed around that,
#     the vendor `dmgbuild-bundle` tool it downloads is a macOS Mach-O
#     binary, not Linux-executable. See
#     docs/macos/MACOS_LINUX_APP_PACKAGING.md §9.1 for the full investigation.
#   - Never represents its output as production-ready. Real, signed,
#     notarized macOS releases still require macOS/CI hardware — see
#     docs/macos/MACOS_LINUX_APP_PACKAGING.md.
#
# Output goes to a new, clearly-separate directory
# (release-macos-linux-build/) at the repo root — never into
# apps/desktop/release (the real Windows/Linux/mac-release output dir) or
# apps/desktop/out (the electron-vite build output), so this can never
# collide with or overwrite a real release.
set -Eeuo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
REPO_ROOT="$(pwd)"

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "✗ This script packages macOS targets FROM Linux; host is $(uname -s), not Linux." >&2
  exit 1
fi

SUDO="${SUDO:-sudo -n}"
DESKTOP_BUILD_IMAGE="electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64"

if ! $SUDO docker image inspect "$DESKTOP_BUILD_IMAGE" >/dev/null 2>&1; then
  echo "✗ Pinned desktop-build image not present. Run: bash scripts/setup-desktop-build-env.sh" >&2
  exit 1
fi

MODE="${1:-release}" # "release" or "smoketest" — label only, same process either way.
LABEL="unsigned"
if [[ "$MODE" == "smoketest" ]]; then
  LABEL="unsigned-smoketest"
fi

OUT_DIR="$REPO_ROOT/release-macos-linux-build"
mkdir -p "$OUT_DIR"

VERSION="$(node -e "console.log(require('$REPO_ROOT/apps/desktop/package.json').version)")"
echo "▶ building macOS .app + .zip for BlissWork $VERSION (x64 + arm64), UNSIGNED, from Linux"
echo "  label: $LABEL"
echo "  output: $OUT_DIR"

build_arch() {
  local arch="$1"
  local arch_out="$OUT_DIR/mac-${arch}"
  mkdir -p "$arch_out"
  echo "▶ [$arch] electron-vite build + electron-builder --mac zip"
  $SUDO docker run --rm --init \
    -v "$REPO_ROOT:/workspace" \
    -v desktop_node_modules:/workspace/node_modules \
    -v desktop_electron_cache:/root/.cache/electron \
    -v desktop_builder_cache:/root/.cache/electron-builder \
    -e ELECTRON_MAJOR_VER=42 \
    -e CSC_IDENTITY_AUTO_DISCOVERY=false \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -w /workspace/apps/desktop \
    "$DESKTOP_BUILD_IMAGE" \
    bash -c "
      set -Eeuo pipefail
      node /workspace/node_modules/.bin/electron-vite build
      node /workspace/node_modules/.bin/electron-builder --mac zip --${arch} --publish never \
        -c.directories.output=/workspace/release-macos-linux-build/mac-${arch} \
        -c.artifactName='BlissWork-mac-${arch}-${LABEL}-\${version}.\${ext}'
      chown -R \"\$HOST_UID:\${HOST_GID:-\$HOST_UID}\" /workspace/release-macos-linux-build 2>/dev/null || true
    "
}

build_arch "x64"
build_arch "arm64"

echo
echo "⚠ These artifacts are UNSIGNED and NOT notarized. They are for"
echo "  dev/smoke-test/inspection on Linux only — never distribute them as a"
echo "  production release. Production macOS releases still require building"
echo "  and notarizing on real macOS/CI hardware."
echo
echo "▶ artifacts:"
find "$OUT_DIR" -maxdepth 2 -name '*.zip' -o -maxdepth 2 -name '*.app' 2>/dev/null
echo
echo "▶ done. Output: $OUT_DIR"
