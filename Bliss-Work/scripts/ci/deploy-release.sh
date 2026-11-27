#!/usr/bin/env bash
# Deploy an immutable release manifest to the production host over SSH.
# Orchestration only: this host does NOT build, does NOT push, and holds only the
# deployment SSH key. The production host pulls image@digest from the registry
# with its own READ-ONLY credential and runs the existing `make prod-deploy`
# (guard, lock, health gates, smoke tests, automatic rollback).
#
#   deploy-release.sh <manifest.json>
#
# Environment: SSH_KEY SSH_USER PROD_HOST PROD_REPO_DIR RELEASE_ID IMAGE_TAG
#              GIT_COMMIT_FULL REGISTRY NAMESPACE RELEASE_BRANCH
#
# Exit status:
#   0   DEPLOYED            every gate passed on the production host
#   10  ROLLED_BACK         the deploy failed; the previous release was restored and verified
#   11  ROLLBACK_FAILED     the deploy failed AND the rollback did not verify — page a human
#   12  FAILED              failed (or aborted) and no rollback result was reported
#   13  NOT_DEPLOYED        refused before anything changed (checkout/manifest transfer)
set -uo pipefail

manifest="${1:?manifest}"
: "${SSH_KEY:?}" "${SSH_USER:?}" "${PROD_HOST:?}" "${PROD_REPO_DIR:?}" "${RELEASE_ID:?}" "${IMAGE_TAG:?}"
: "${GIT_COMMIT_FULL:?}" "${REGISTRY:?}" "${NAMESPACE:?}" "${RELEASE_BRANCH:?}"
here="$(cd "$(dirname "$0")" && pwd)"
ci_dir="${CI_DIR:-.release-ci}"; mkdir -p "$ci_dir"
log="${ci_dir}/deploy.log"

ssh_cmd=(ssh -T -i "${SSH_KEY}" -o StrictHostKeyChecking=yes -o BatchMode=yes "${SSH_USER}@${PROD_HOST}")
sha="$(sha256sum "$manifest" | cut -d' ' -f1)"
remote_manifest=".deploy/releases/${RELEASE_ID}/incoming.json"

echo "Deploying release ${RELEASE_ID} (commit ${GIT_COMMIT_FULL}, manifest sha256 ${sha}) to ${PROD_HOST}"

echo "--- 1/3 sync the production checkout to the release commit"
"${ssh_cmd[@]}" bash -s -- "${PROD_REPO_DIR}" "${RELEASE_BRANCH}" "${GIT_COMMIT_FULL}" < "${here}/remote-sync.sh" \
  || { echo "NOT DEPLOYED: the production checkout could not be brought to the release commit" >&2; exit 13; }

echo "--- 2/3 transfer the release manifest"
"${ssh_cmd[@]}" "mkdir -p '${PROD_REPO_DIR}/.deploy/releases/${RELEASE_ID}' && cat > '${PROD_REPO_DIR}/${remote_manifest}'" < "$manifest" \
  || { echo "NOT DEPLOYED: could not transfer the manifest" >&2; exit 13; }

echo "--- 3/3 deploy (pull by digest, health, readiness, smoke, digest check; automatic rollback on failure)"
"${ssh_cmd[@]}" "make -C '${PROD_REPO_DIR}' prod-deploy IMAGE_TAG='${IMAGE_TAG}' REGISTRY='${REGISTRY}' NAMESPACE='${NAMESPACE}' RELEASE_MANIFEST='${remote_manifest}' RELEASE_MANIFEST_SHA256='${sha}'" 2>&1 | tee "$log"
rc=${PIPESTATUS[0]}

if [ "$rc" -eq 0 ]; then
  echo "DEPLOY_STATUS=DEPLOYED"; exit 0
elif grep -q 'BLISSWORK_ROLLBACK_RESULT=SUCCESS' "$log"; then
  echo "DEPLOY_STATUS=ROLLED_BACK"; exit 10
elif grep -q 'BLISSWORK_ROLLBACK_RESULT=FAILED' "$log"; then
  echo "DEPLOY_STATUS=ROLLBACK_FAILED"; exit 11
fi
echo "DEPLOY_STATUS=FAILED (exit ${rc}, no rollback result reported)"; exit 12
