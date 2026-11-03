#!/usr/bin/env bash
# One-time (or idempotent, safe to re-run) setup for `make desktop-release-local`
# on a NEW host — run this once after migrating from the VPS to a VM (or any
# fresh machine) before the first `make desktop-release-local` there.
#
# Pins the EXACT image digest that produced every known-good desktop release
# through 0.3.24, rather than the floating `:wine` tag — so a future upstream
# publish to that tag can never silently change the build environment again.
# Investigated and confirmed 2026-11-03: that image bundles Node 24.15.0 /
# npm 11.12.1 / Wine 11.0, which differs from this repo's own host-level
# Wine/Node versions — that mismatch is an open regression candidate for the
# 0.3.26 Windows black-screen issue. Building inside this pinned image removes
# that variable from every future local desktop release, on any host.
set -Eeuo pipefail

IMAGE="electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64"

command -v docker >/dev/null 2>&1 || {
  echo "✗ Docker is required. Install it first (this script does not install Docker itself)." >&2
  exit 1
}

SUDO=""
docker info >/dev/null 2>&1 || SUDO="sudo"

echo "▶ Pulling pinned desktop-build image (Node 24.15.0 / npm 11.12.1 / Wine 11.0)..."
$SUDO docker pull "$IMAGE"

echo "▶ Tagging as electronuserland/builder:wine-pinned for readable reference..."
$SUDO docker tag "$IMAGE" electronuserland/builder:wine-pinned

echo "▶ Creating persistent build-cache volumes (safe to re-run; no-ops if they already exist)..."
for vol in desktop_node_modules desktop_electron_cache desktop_builder_cache; do
  $SUDO docker volume create "$vol" >/dev/null
  echo "  ✓ $vol"
done

echo
echo "Done. make desktop-release-local will now use this pinned image automatically."
