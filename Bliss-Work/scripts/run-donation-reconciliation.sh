#!/usr/bin/env bash
# Reconcile BlissWork-owned donations against Razorpay -- the scheduled wrapper for
# app/jobs/run_donation_reconciliation.py (see its docstring). Separate from run-billing-reconciliation.sh on purpose:
# credit purchases and donations are different business processes and one must never fail or delay the other.
#
#   bash scripts/run-donation-reconciliation.sh                  # reconcile
#   RECONCILE_DRY_RUN=1 bash scripts/run-donation-reconciliation.sh   # report only
#
# STAGING first: defaults point at the isolated docker-compose.billing-staging.yml stack (Razorpay TEST keys). Point
# COMPOSE_FILE / SERVICE_NAME at production only after the owner authorises live donation checkout.
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.billing-staging.yml}"
SERVICE_NAME="${SERVICE_NAME:-billing-svc-staging}"
export COMPOSE_FILE
cd "$REPO_DIR"

detect_docker_sudo

if ! compose ps --status running --services 2>/dev/null | grep -qx "$SERVICE_NAME"; then
  echo "$SERVICE_NAME is not running — cannot run reconciliation" >&2
  exit 1
fi

args=()
[ -n "${RECONCILE_DRY_RUN:-}" ] && args+=(--dry-run)
[ -n "${RECONCILE_LIMIT:-}" ] && args+=(--limit "$RECONCILE_LIMIT")

# Captured and re-emitted so the output lands in THIS unit's journal — see
# run_and_capture_for_journald() in lib/compose-job.sh.
run_and_capture_for_journald compose exec -T "$SERVICE_NAME" python -m app.jobs.run_donation_reconciliation "${args[@]}"
exit $?
