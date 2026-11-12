#!/usr/bin/env bash
# AEIV billing reconciliation + inbox worker (every 15 minutes, systemd timer).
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
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.prod.yml}"
export COMPOSE_FILE
cd "$REPO_DIR"

detect_docker_sudo

if ! compose ps --status running --services 2>/dev/null | grep -qx auth-svc; then
  echo "auth-svc is not running — cannot run the billing sync" >&2
  exit 1
fi

run_and_capture_for_journald compose exec -T auth-svc python -m app.jobs.billing_sync
exit $?
