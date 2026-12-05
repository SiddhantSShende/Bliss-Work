#!/usr/bin/env bash
# Permanently delete organisations whose BILLING grace period has ended (lifecycle Stage 5).
#
#   bash scripts/billing-deletion.sh                         # DRY RUN (the default): report only
#   BILLING_DELETION_EXECUTE=1 bash scripts/billing-deletion.sh   # actually delete
#
# NOT installed by anything. Installing a timer for it, and turning EXECUTE on, are separate, authorised steps.
#
# ── Ordering ─────────────────────────────────────────────────────────────────
# Same slot and reason as purge-orgs.sh: AFTER the 02:30 backup (05:00 UTC), so the newest dump predates the deletion.
# Never run it with EXECUTE=1 outside that slot without confirming a fresh backup exists.
#
# ── What it checks (all in app/billing/deletion.py) ──────────────────────────
# Every job is re-verified under the subscription row lock immediately before it deletes: still pending, resolver says
# DELETION_PENDING and now >= expiry + 7 days, no live grant, a paid subscription history, no unapplied AEIV events,
# AEIV (when configured) asked for the current snapshot first. A renewed organisation is never deleted.
#
# ── If it fails ──────────────────────────────────────────────────────────────
# Non-zero exit when any deletion FAILED (the job is marked failed and retried next run; logs carry
# billing_deletion_failed / billing_deletion_stuck for alerting).
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.prod.yml}"
export COMPOSE_FILE
cd "$REPO_DIR"

detect_docker_sudo

if ! compose ps --status running --services 2>/dev/null | grep -qx auth-svc; then
  echo "auth-svc is not running — cannot run the billing deletion job" >&2
  exit 1
fi

args=()
[ -n "${BILLING_DELETION_EXECUTE:-}" ] && args=(--execute)

run_and_capture_for_journald compose exec -T auth-svc python -m app.jobs.billing_deletion "${args[@]}"
exit $?
