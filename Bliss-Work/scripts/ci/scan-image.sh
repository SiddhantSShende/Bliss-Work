#!/usr/bin/env bash
# Scan ONE image, by DIGEST, straight from the registry.
#
#   scan-image.sh <image> <digest>
#
# Scanning `registry/ns/image@sha256:...` with --image-src remote means the
# thing scanned is, byte for byte, the thing that goes into the release
# manifest — not a local copy, not a tag that could move.
#
# Trivy is run with --exit-code 0 on purpose: a non-zero exit from it then
# means the SCANNER failed (network, DB, auth), which must fail the stage. What
# counts as a blocking finding is decided in one place, by
# `release-manifest.mjs security-gate`, from the JSON report.
#
# Environment: REGISTRY NAMESPACE SECURITY_SEVERITY SECURITY_IGNORE_UNFIXED
set -euo pipefail

image="${1:?image}"; digest="${2:?digest}"
: "${REGISTRY:?}" "${NAMESPACE:?}"
ci_dir="${CI_DIR:-.release-ci}"
severity="${SECURITY_SEVERITY:-HIGH,CRITICAL}"
mkdir -p "${ci_dir}/scan"

case "${digest}" in sha256:*) ;; *) echo "[${image}] refusing to scan a non-digest reference '${digest}'" >&2; exit 2 ;; esac
ref="${REGISTRY}/${NAMESPACE}/${image}@${digest}"

flags=(--image-src remote --scanners vuln --severity "${severity}" --exit-code 0 --no-progress --format json)
if [ "${SECURITY_IGNORE_UNFIXED:-true}" = "true" ]; then flags+=(--ignore-unfixed); fi

started=$(date +%s)
echo "[${image}] scan start   ${ref}  severity=${severity} ignore-unfixed=${SECURITY_IGNORE_UNFIXED:-true}"
trivy image "${flags[@]}" --output "${ci_dir}/scan/${image}.json" "${ref}"
echo "[${image}] scan end     duration=$(( $(date +%s) - started ))s report=${ci_dir}/scan/${image}.json"
