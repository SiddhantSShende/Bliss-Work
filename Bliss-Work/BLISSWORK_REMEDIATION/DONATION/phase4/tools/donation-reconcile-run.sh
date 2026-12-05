#!/usr/bin/env bash
# PROPOSED (not installed). Replaces the bare `docker exec ... run_donation_reconciliation` in blisswork-donation-reconciliation.service so that every run
# leaves a machine-readable verdict and failures/discrepancies notify someone. No change to billing-svc code or image.
# States: ok | skipped | discrepancies | failed.   Exit: 0 ok/skipped, 1 failed, 2 discrepancies, 3 = notification could not be delivered.
# EXPECT_ACTIVE=1 (set once payments are enabled): a run that SKIPPED because Razorpay is disabled counts as FAILED (the job is not doing its work).
set -Eeuo pipefail; umask 077
CONF="${DONATION_MONITOR_ENV:-/etc/blisswork/donation-monitor.env}"; [ -r "$CONF" ] && . "$CONF"
BILLING_CONTAINER="${BILLING_CONTAINER:-task-board-prod-billing-svc-1}"; STATE_DIR="${STATE_DIR:-/var/lib/blisswork/donation-reconcile}"
JOB_TIMEOUT="${JOB_TIMEOUT:-240}"; DOCKER="${DOCKER:-docker}"; EXPECT_ACTIVE="${EXPECT_ACTIVE:-0}"; REPEAT_MINUTES="${REPEAT_MINUTES:-60}"
. "$(dirname "${BASH_SOURCE[0]}")/donation-notify.sh"
mkdir -p "$STATE_DIR"; chmod 700 "$STATE_DIR"; out="$(mktemp)"; trap 'rm -f "$out"' EXIT
started=$(date +%s); set +e
timeout "$JOB_TIMEOUT" $DOCKER exec "$BILLING_CONTAINER" python -m app.jobs.run_donation_reconciliation >"$out" 2>&1; rc=$?
set -e; finished=$(date +%s)
verdict="$(python3 -I - "$out" "$rc" "$EXPECT_ACTIVE" "$STATE_DIR/status.json" "$started" "$finished" "$REPEAT_MINUTES" <<'PY'
import json, sys, time, os
out, rc, expect, status_path, started, finished, repeat = sys.argv[1], int(sys.argv[2]), sys.argv[3] == "1", sys.argv[4], int(sys.argv[5]), int(sys.argv[6]), int(sys.argv[7])
skipped, complete = False, None
for line in open(out, errors="replace"):
    line = line.strip()
    if not line.startswith("{"): continue
    try: o = json.loads(line)
    except ValueError: continue
    if o.get("event") == "donation_reconcile_skipped": skipped = True
    if o.get("event") == "donation_reconcile_job_complete": complete = o
keys = ("abandoned", "checked", "applied", "anomalies", "unavailable", "failed", "refunds_resolved")
stats, reason = {}, ""
if rc == 124: state, reason = "failed", "timeout"
elif rc != 0: state, reason = "failed", f"exit {rc}"
elif skipped: state, reason = ("failed", "skipped while payments are expected to be active") if expect else ("skipped", "razorpay not configured")
elif complete is None: state, reason = "failed", "no completion line in the job output"
else:
    stats = {k: int(complete.get(k, 0) or 0) for k in keys}
    bad = [k for k in ("anomalies", "failed", "unavailable") if stats[k] > 0]
    state, reason = ("discrepancies", ",".join(f"{k}={stats[k]}" for k in bad)) if bad else ("ok", "")
prev = {}
try: prev = json.load(open(status_path))
except (OSError, ValueError): pass
now = finished
consec = (prev.get("consecutive_bad", 0) + 1) if state in ("failed", "discrepancies") else 0
changed = state != prev.get("state")
due = state in ("failed", "discrepancies") and (changed or not prev.get("notify_ok", True) or now - prev.get("last_notified_ts", 0) >= repeat * 60)
recovered = state in ("ok", "skipped") and prev.get("state") in ("failed", "discrepancies")
new = {"state": state, "reason": reason, "stats": stats, "started_ts": started, "finished_ts": finished, "consecutive_bad": consec,
       "last_ok_ts": now if state == "ok" else prev.get("last_ok_ts", 0), "last_notified_ts": prev.get("last_notified_ts", 0), "notify_ok": prev.get("notify_ok", True)}
tmp = status_path + ".tmp"; json.dump(new, open(tmp, "w")); os.replace(tmp, status_path)
print(json.dumps({"state": state, "reason": reason, "notify": "recovered" if recovered else ("alert" if due else "none"), "consecutive": consec}))
PY
)"
state="$(python3 -I -c 'import json,sys;print(json.loads(sys.argv[1])["state"])' "$verdict")"; action="$(python3 -I -c 'import json,sys;print(json.loads(sys.argv[1])["notify"])' "$verdict")"
reason="$(python3 -I -c 'import json,sys;print(json.loads(sys.argv[1])["reason"])' "$verdict")"
echo "donation reconciliation: $verdict"
nrc=0
if [ "$action" = "alert" ]; then lvl=error; [ "$state" = "failed" ] && lvl=critical; notify "$lvl" "donation reconciliation $state" "$reason (container $BILLING_CONTAINER)" || nrc=$?; python3 -I - "$STATE_DIR/status.json" "$nrc" <<'PY'
import json,sys,time; p=sys.argv[1]; d=json.load(open(p)); d["notify_ok"]=(sys.argv[2]=="0")
if d["notify_ok"]: d["last_notified_ts"]=int(time.time())   # a FAILED delivery is not recorded as notified, so the next run retries it
json.dump(d,open(p,"w"))
PY
elif [ "$action" = "recovered" ]; then notify recovered "donation reconciliation recovered" "state is now $state" || true; fi
[ "$state" = "ok" ] && { heartbeat || true; }
[ "$nrc" -ne 0 ] && { echo "NOTIFICATION FAILED (rc=$nrc): see journald tag blisswork-donation" >&2; exit 3; }
case "$state" in ok|skipped) exit 0 ;; discrepancies) exit 2 ;; *) exit 1 ;; esac
