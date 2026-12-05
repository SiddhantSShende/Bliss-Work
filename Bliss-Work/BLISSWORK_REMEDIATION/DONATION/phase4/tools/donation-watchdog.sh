#!/usr/bin/env bash
# PROPOSED (not installed). Independent of the reconciliation unit (own timer, every 5 min), so it also catches "the job never ran".
# Checks: billing replica health, reconciliation freshness/verdict, database consistency (consistency-check.sql). Alerts are de-duplicated and repeat
# every REPEAT_MINUTES; a recovery notice is sent; a success heartbeat is pinged for an external dead-man's switch.
# EXPECT_ACTIVE=0 (dark deployment): only billing health + consistency are checked, and a missing reconciliation status is NOT an alert.
set -Eeuo pipefail; umask 077
CONF="${DONATION_MONITOR_ENV:-/etc/blisswork/donation-monitor.env}"; [ -r "$CONF" ] && . "$CONF"
STATE_DIR="${STATE_DIR:-/var/lib/blisswork/donation-reconcile}"; DOCKER="${DOCKER:-docker}"; EXPECT_ACTIVE="${EXPECT_ACTIVE:-0}"
STALE_MINUTES="${STALE_MINUTES:-25}"; REPEAT_MINUTES="${REPEAT_MINUTES:-60}"; BILLING_CONTAINERS="${BILLING_CONTAINERS:-task-board-prod-billing-svc-1 task-board-prod-billing-svc-2}"
PG_EXEC="${PG_EXEC:-}"; HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/donation-notify.sh"; mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"
problems=(); worst=error; now=$(date +%s)
for c in $BILLING_CONTAINERS; do h="$($DOCKER inspect -f '{{.State.Health.Status}}' "$c" 2>/dev/null || echo missing)"; [ "$h" = healthy ] || { problems+=("billing container $c is $h"); worst=critical; }; done
if [ -f "$STATE_DIR/status.json" ]; then
  v="$(python3 -I - "$STATE_DIR/status.json" "$now" "$STALE_MINUTES" <<'PY'
import json,sys; d=json.load(open(sys.argv[1])); now=int(sys.argv[2]); age=(now-d.get("finished_ts",0))//60
msg=[]
if age>int(sys.argv[3]): msg.append(f"reconciliation has not completed for {age} min (last state {d.get('state')})")
elif d.get("state") in ("failed","discrepancies"): msg.append(f"last reconciliation {d['state']}: {d.get('reason','')}")
print("; ".join(msg))
PY
)"; [ -n "$v" ] && { problems+=("$v"); worst=critical; }
elif [ "$EXPECT_ACTIVE" = 1 ]; then problems+=("reconciliation has never produced a status file"); worst=critical; fi
if [ -n "$PG_EXEC" ]; then
  if rows="$($PG_EXEC < "$HERE/consistency-check.sql" 2>&1)"; then
    while IFS='|' read -r name sev n; do [ -n "${n:-}" ] && [ "$n" -gt 0 ] 2>/dev/null && { problems+=("consistency: $name=$n"); [ "$sev" = critical ] && worst=critical; }; done < <(printf '%s\n' "$rows" | grep -E '^[a-z_]+\|(critical|warning)\|[0-9]+$' || true)
  else problems+=("consistency check could not run"); worst=critical; fi
fi
sig="$(printf '%s;' "${problems[@]:-}" | sha256sum | cut -c1-16)"; W="$STATE_DIR/watchdog.json"
prev_sig="$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1])).get("sig",""))' "$W" 2>/dev/null || true)"; prev_ts="$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1])).get("ts",0))' "$W" 2>/dev/null || echo 0)"
nrc=0
if [ "${#problems[@]}" -gt 0 ]; then
  if [ "$sig" != "$prev_sig" ] || [ $((now - prev_ts)) -ge $((REPEAT_MINUTES * 60)) ]; then
    notify "$worst" "donation monitor: ${#problems[@]} problem(s)" "$(printf '%s; ' "${problems[@]}")" || nrc=$?; printf '{"sig":"%s","ts":%s,"notify_ok":%s}' "$([ $nrc = 0 ] && echo "$sig" || echo retry)" "$now" "$([ $nrc = 0 ] && echo true || echo false)" > "$W"   # undelivered => signature "retry" => resent next run
  fi
  echo "PROBLEMS: ${problems[*]}"; [ "$nrc" -ne 0 ] && exit 3; exit 1
fi
[ -n "$prev_sig" ] && [ "$prev_sig" != "$(printf '%s;' '' | sha256sum | cut -c1-16)" ] && notify recovered "donation monitor recovered" "all checks pass" || true
printf '{"sig":"%s","ts":%s,"notify_ok":true}' "$(printf '%s;' '' | sha256sum | cut -c1-16)" "$now" > "$W"; heartbeat || true; echo "ALL CLEAR"
