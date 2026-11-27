#!/usr/bin/env bash
# Build ONE image with BuildKit and push it to the registry as a release CANDIDATE.
#
#   build-image.sh <image> <context> <dockerfile> [extra docker build args...]
#
# Called once per image by the Jenkinsfile's parallel build batches, so it must
# be self-contained and safe to run concurrently for different images.
#
# What it guarantees:
#   * Images are pushed straight from BuildKit (--push). There is NO --load, so
#     nothing is duplicated into the Build VM's Docker image store; the
#     candidate is scanned and verified as the exact registry artifact.
#   * The per-image registry cache is kept: --cache-from / --cache-to
#     type=registry,...:buildcache,mode=max (unchanged from the old pipeline).
#   * The cache is an optimisation only. A missing cache is a normal cold
#     build. An unusable cache (corrupt/unreadable) triggers ONE clean retry
#     without --cache-from. A cache EXPORT failure (ignore-error=true) never
#     fails the build and never changes the pushed image.
#   * The pushed digest is read from BuildKit's own metadata file and written
#     to .release-ci/build/<image>.json. That digest, not a tag, is the
#     identity of the artifact for every later stage.
#
# Environment: REGISTRY NAMESPACE BUILDX_BUILDER BUILD_NUMBER GIT_COMMIT_FULL
#              (CI_DIR defaults to .release-ci, MANIFEST_TOOL to the node helper)
set -euo pipefail

image="${1:?image}"; context="${2:?context}"; dockerfile="${3:?dockerfile}"; shift 3
: "${REGISTRY:?}" "${NAMESPACE:?}" "${BUILDX_BUILDER:?}" "${BUILD_NUMBER:?}" "${GIT_COMMIT_FULL:?}"
ci_dir="${CI_DIR:-.release-ci}"
tool="${MANIFEST_TOOL:-$(dirname "$0")/release-manifest.mjs}"

repo="${REGISTRY}/${NAMESPACE}/${image}"
candidate="${repo}:cand-b${BUILD_NUMBER}"
cache="${repo}:buildcache"
meta="${ci_dir}/build/${image}.metadata.json"
log="${ci_dir}/build/${image}.log"
mkdir -p "${ci_dir}/build"

# Failures that mean "the cache could not be used", as opposed to "the Dockerfile is broken".
CACHE_FAILURE_RE='failed to configure registry cache importer|error importing cache manifest|cache importer|importing cache manifest from .*(error|failed)'

attempt() { # $1 = cached | clean
  local cache_from=()
  if [ "$1" = cached ]; then cache_from=(--cache-from "type=registry,ref=${cache}"); fi
  rm -f "$meta"
  docker buildx build \
    --builder "${BUILDX_BUILDER}" \
    --file "${dockerfile}" \
    --tag "${candidate}" \
    ${cache_from[@]+"${cache_from[@]}"} \
    --cache-to "type=registry,ref=${cache},mode=max,image-manifest=true,oci-mediatypes=true,ignore-error=true" \
    --label "org.opencontainers.image.revision=${GIT_COMMIT_FULL}" \
    --metadata-file "${meta}" \
    --push \
    "$@" \
    "${context}"
}

started=$(date +%s)
echo "[${image}] build start  context=${context} dockerfile=${dockerfile}"
echo "[${image}] cache        from=${cache} to=${cache} mode=max (export errors are non-fatal)"
echo "[${image}] candidate    ${candidate}"

mode=cached
set +e
attempt cached "$@" 2>&1 | tee "${log}"
rc=${PIPESTATUS[0]}
set -e

if [ "$rc" -ne 0 ] && grep -Eq "${CACHE_FAILURE_RE}" "${log}"; then
  echo "[${image}] WARNING: build failed while using the registry cache (rc=${rc}); retrying ONCE from a clean state without --cache-from"
  mode=clean-retry
  set +e
  attempt clean "$@" 2>&1 | tee "${log}.retry"
  rc=${PIPESTATUS[0]}
  set -e
fi

ended=$(date +%s)
if [ "$rc" -ne 0 ]; then
  echo "[${image}] build FAILED (rc=${rc}) after $((ended - started))s" >&2
  exit "$rc"
fi

node "${tool}" record-build \
  --image "${image}" --metadata "${meta}" --out "${ci_dir}/build/${image}.json" \
  --ref "${candidate}" --cache-ref "${cache}" --cache-mode "${mode}" \
  --started-epoch "${started}" --ended-epoch "${ended}"
echo "[${image}] build end    duration=$((ended - started))s cache-mode=${mode} push=OK"
