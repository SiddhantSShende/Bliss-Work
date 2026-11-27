#!/usr/bin/env bash
# Runs ON THE PRODUCTION HOST (piped over ssh by deploy-release.sh):
#
#     ssh host bash -s -- <repo-dir> <branch> <expected-commit> < remote-sync.sh
#
# Brings the production checkout to the release commit — fast-forward only, the
# same rule `make prod-deploy` itself applies — so the Makefile, compose files
# and scripts that will deploy the release are the ones the release was built
# from. It never builds, never pushes, and never touches a running service.
set -euo pipefail

dir="${1:?repo dir}"; branch="${2:?branch}"; want="${3:?expected commit}"
cd "$dir"

[ "$(git rev-parse --abbrev-ref HEAD)" = "$branch" ] \
  || { echo "production checkout is on '$(git rev-parse --abbrev-ref HEAD)', not '$branch'" >&2; exit 20; }
[ -z "$(git status --porcelain)" ] \
  || { echo "production checkout has uncommitted changes; refusing to deploy" >&2; exit 20; }

git fetch --prune origin
git merge --ff-only "origin/${branch}"

have="$(git rev-parse HEAD)"
[ "$have" = "$want" ] \
  || { echo "after fast-forward the checkout is at ${have}, but the release is for ${want}" >&2; exit 21; }
grep -q RELEASE_MANIFEST Makefile \
  || { echo "this checkout's Makefile has no RELEASE_MANIFEST support" >&2; exit 22; }
[ -f scripts/ci/release-manifest.mjs ] \
  || { echo "scripts/ci/release-manifest.mjs is missing from the checkout" >&2; exit 22; }
echo "production checkout is at the release commit ${have}"
