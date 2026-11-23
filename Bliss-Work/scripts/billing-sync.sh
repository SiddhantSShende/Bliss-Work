#!/usr/bin/env bash
# Subscription lifecycle tick + AEIV reconciliation (every 15 minutes, systemd timer).
#
#   bash scripts/billing-sync.sh
#
# Retries stuck webhook events, pulls any events a missed webhook left out, and
# asks AEIV for the snapshot of organizations that should have renewed. All of it
# is idempotent, so overlapping or repeated runs are harmless.
#
# Non-zero exit turns the unit red and should stay red until someone looks: a
# swallowed failure is indistinguishable from "nothing to do".
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_DIR"

detect_docker_sudo

# Find a healthy auth-svc container by its compose labels and `docker exec` into it.
# Deliberately NOT `docker compose ps/exec`: the shared compose() helper does not pass
# --env-file .env.prod, so compose cannot even interpolate docker-compose.prod.yml here
# and reports every service as "not running" (it did exactly that to this job, and still
# does to the other scripts that use it). The job takes a database advisory lock, so it
# does not matter which replica runs it, nor that two runs may overlap.
PROJECT="${COMPOSE_PROJECT_NAME:-task-board-prod}"
CID="$($DOCKER ps --filter "label=com.docker.compose.project=$PROJECT" \
        --filter "label=com.docker.compose.service=auth-svc" --filter status=running \
        --filter health=healthy --format '{{.ID}}' | head -n 1)"
if [ -z "$CID" ]; then
  echo "no healthy auth-svc container in project $PROJECT — cannot run the billing sync" >&2
  exit 1
fi

run_and_capture_for_journald $DOCKER exec "$CID" python -m app.jobs.billing_sync
exit $?
