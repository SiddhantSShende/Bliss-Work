#!/usr/bin/env bash
# The Build VM's record of the last release that passed every gate. Unchanged
# images in the next release take their digests from it (never from :latest).
#
#   release-state.sh load-previous     copy the current release to .release-ci/previous.json
#                                      exit 0 = loaded, 3 = none/unusable (caller builds everything)
#   release-state.sh commit <manifest> record <manifest> as the current release (atomic)
#
# State lives in $RELEASE_STATE_DIR (default $HOME/.blisswork-ci/releases):
#   <release-id>/manifest.json   one directory per release, kept
#   current                      the release id of the latest recorded release
# Losing it is safe: the next build simply has no baseline and builds every image.
#
# Environment: REGISTRY NAMESPACE (the baseline must be for this registry)
set -euo pipefail

state="${RELEASE_STATE_DIR:-$HOME/.blisswork-ci/releases}"
ci_dir="${CI_DIR:-.release-ci}"
tool="${MANIFEST_TOOL:-$(dirname "$0")/release-manifest.mjs}"

case "${1:-}" in
  load-previous)
    rm -f "${ci_dir}/previous.json"
    [ -f "${state}/current" ] || { echo "release state: no previous release recorded in ${state}"; exit 3; }
    id="$(tr -d '[:space:]' < "${state}/current")"
    f="${state}/${id}/manifest.json"
    [ -f "$f" ] || { echo "release state: 'current' names ${id} but ${f} is missing"; exit 3; }
    if ! node "$tool" validate --manifest "$f" --registry "${REGISTRY}" --namespace "${NAMESPACE}" --require-eligible >/dev/null 2>&1; then
      echo "release state: previous release ${id} is not valid/eligible for ${REGISTRY}/${NAMESPACE}; ignoring it"
      exit 3
    fi
    mkdir -p "$ci_dir"
    cp -f "$f" "${ci_dir}/previous.json"
    echo "release state: previous release ${id} (commit $(node "$tool" field --manifest "$f" --key git_commit))"
    ;;
  commit)
    m="${2:?manifest}"
    node "$tool" validate --manifest "$m" --require-eligible >/dev/null
    id="$(node "$tool" field --manifest "$m" --key release_id)"
    mkdir -p "${state}/${id}"
    cp -f "$m" "${state}/${id}/manifest.json.tmp.$$"
    mv -f "${state}/${id}/manifest.json.tmp.$$" "${state}/${id}/manifest.json"
    printf '%s\n' "$id" > "${state}/current.tmp.$$"
    mv -f "${state}/current.tmp.$$" "${state}/current"
    echo "release state: recorded ${id} as the current release"
    ;;
  *)
    echo "usage: release-state.sh load-previous | commit <manifest>" >&2
    exit 2
    ;;
esac
