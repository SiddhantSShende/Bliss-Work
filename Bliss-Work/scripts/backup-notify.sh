#!/usr/bin/env bash
# Failure notification for the backup units, with NO dependency on Prometheus/Alertmanager (this host runs neither).
#
#   blisswork-backup.service:  OnFailure=blisswork-backup-notify@%n.service      (see infra/systemd/blisswork-backup-notify@.service)
#   blisswork-backup-freshness.timer calls:  scripts/backup-notify.sh --freshness
#
# Always: a CRIT line in the journal (`journalctl -p crit -t blisswork-backup`) and a flag file /run/blisswork-backup.FAILED
# (cheap for a login banner / monitoring agent to test). Optionally: a webhook POST of a short text body to
# $BACKUP_ALERT_WEBHOOK (from /etc/blisswork-backup.env; the URL is a secret and is never printed or logged).
# The body names the host, the unit and the reason — never paths to keys, dump contents or credentials.
#
#   scripts/backup-notify.sh <unit-or-reason>      announce a failure now
#   scripts/backup-notify.sh --freshness           announce only if the newest SIGNED manifest is older than $BACKUP_MAX_AGE_HOURS (26)
#   scripts/backup-notify.sh --clear               remove the flag file (the next successful run does this itself)
#
# Env: BACKUP_DIR (/var/backups/blisswork), BACKUP_MAX_AGE_HOURS (26), BACKUP_ALERT_WEBHOOK (optional), BACKUP_FLAG_FILE
set -Eeuo pipefail
DIR="${BACKUP_DIR:-/var/backups/blisswork}"
MAX_H="${BACKUP_MAX_AGE_HOURS:-26}"
FLAG="${BACKUP_FLAG_FILE:-/run/blisswork-backup.FAILED}"
HOST="$(hostname -s)"

announce() {  # $1 = reason
  local reason="$1" msg
  msg="BlissWork backup FAILED on ${HOST}: ${reason} at $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  logger -t blisswork-backup -p user.crit -- "$msg" 2>/dev/null || echo "$msg" >&2
  printf '%s\n' "$msg" > "$FLAG" 2>/dev/null || true
  if [ -n "${BACKUP_ALERT_WEBHOOK:-}" ]; then
    # --fail so an HTTP error is an error; stdout/stderr discarded so the URL (a secret) can never reach a log.
    if ! printf '{"text":"%s"}' "$msg" | curl -fsS --max-time 15 -H 'Content-Type: application/json' \
           --data-binary @- "$BACKUP_ALERT_WEBHOOK" >/dev/null 2>&1; then
      logger -t blisswork-backup -p user.err -- "webhook delivery FAILED (the journal and ${FLAG} still carry the alert)" 2>/dev/null || true
      return 2
    fi
  fi
}

case "${1:-}" in
  --clear) rm -f "$FLAG"; exit 0 ;;
  --freshness)
    newest="$(ls -1t "$DIR"/*.manifest.json 2>/dev/null | head -n1 || true)"
    if [ -z "$newest" ]; then announce "no signed backup manifest exists in ${DIR}"; exit 1; fi
    age_h=$(( ( $(date +%s) - $(stat -c %Y "$newest") ) / 3600 ))
    if [ "$age_h" -ge "$MAX_H" ]; then announce "newest backup manifest is ${age_h}h old (limit ${MAX_H}h)"; exit 1; fi
    exit 0 ;;
  "") echo "usage: $0 <unit-or-reason> | --freshness | --clear" >&2; exit 64 ;;
  *) announce "unit $1 failed"; exit 0 ;;
esac
