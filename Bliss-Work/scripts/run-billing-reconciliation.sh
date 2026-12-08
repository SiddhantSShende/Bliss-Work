#!/usr/bin/env bash
# Reconcile stale `pending` credit_purchases rows against Razorpay — the
# scheduled-execution wrapper for app/jobs/run_reconciliation.py (see that
# file's docstring for what the job does and app/reconciliation.py for the
# state machine). Catches a lost webhook (network blip, Razorpay's retry
# budget exhausted, our endpoint briefly down) by asking Razorpay directly.
#
#   bash scripts/run-billing-reconciliation.sh                 # reconcile
#   RECONCILE_DRY_RUN=1 bash scripts/run-billing-reconciliation.sh   # report only
#
# ── STAGING ONLY, today ──────────────────────────────────────────────────────
# billing-svc is not a service in docker-compose.prod.yml (it is decommissioned in
# production) — it runs only in the isolated `billing-staging` profile of
# docker-compose.yml (see the header above billing-staging-postgres there) for
# Razorpay test-mode verification. This script's default COMPOSE_FILE, profile and
# service name point at THAT stack. Once billing-svc
# is added to docker-compose.prod.yml, point COMPOSE_FILE at it and change
# SERVICE_NAME below to match — do not repoint this script at a production
# compose file before that service exists there.
#
# ── Why this is worth scheduling at all ──────────────────────────────────────
# A `pending` purchase that never resolves is a customer who paid (or thinks
# they might have) and sees nothing credited. The reconciliation job is the
# only durable recovery path for a lost webhook; it is useless unread from a
# cron job that never runs. See app/jobs/run_reconciliation.py's docstring for
# the recommended 5-10 minute cadence — frequent enough to catch a lost
# webhook promptly, infrequent enough not to hammer Razorpay's API.
#
# ── If it fails ──────────────────────────────────────────────────────────────
# Non-zero exit turns the unit red. A swallowed failure here is indistinguishable
# from "nothing was stale", and the difference matters: one means a paying
# customer's purchase was recovered and the other means it silently was not.
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.yml}"
SERVICE_NAME="${SERVICE_NAME:-billing-svc-staging}"
# The staging stack is a compose PROFILE of docker-compose.yml. COMPOSE_PROFILES must survive
# `sudo` like COMPOSE_FILE does, hence COMPOSE_SUDO_ENV_VARS (see scripts/lib/compose-job.sh).
export COMPOSE_PROFILES="${COMPOSE_PROFILES:-billing-staging}"
COMPOSE_SUDO_ENV_VARS="${COMPOSE_SUDO_ENV_VARS:-} COMPOSE_PROFILES"
export COMPOSE_FILE
cd "$REPO_DIR"

detect_docker_sudo

if ! compose ps --status running --services 2>/dev/null | grep -qx "$SERVICE_NAME"; then
  echo "$SERVICE_NAME is not running — cannot run reconciliation" >&2
  exit 1
fi

args=()
[ -n "${RECONCILE_DRY_RUN:-}" ] && args+=(--dry-run)
[ -n "${RECONCILE_MAX_AGE_MINUTES:-}" ] && args+=(--max-age-minutes "$RECONCILE_MAX_AGE_MINUTES")
[ -n "${RECONCILE_LIMIT:-}" ] && args+=(--limit "$RECONCILE_LIMIT")

# Captured and re-emitted so the output lands in THIS unit's journal — see
# run_and_capture_for_journald() in lib/compose-job.sh.
run_and_capture_for_journald compose exec -T "$SERVICE_NAME" python -m app.jobs.run_reconciliation "${args[@]}"
exit $?
