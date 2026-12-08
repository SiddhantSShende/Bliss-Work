#!/usr/bin/env bash
# Self-test for donation-reconcile-run.sh + donation-watchdog.sh + consistency-check.sql. Uses a FAKE docker (job output/health scripted), a local HTTP
# receiver as the webhook, and a disposable Postgres. Nothing here can reach production, the network, or a real alert channel.
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; REPO="${REPO:-/home/blisswork/projects/bliss-donation-candidate/Bliss-Work}"; IMG="${TEST_IMAGE:-bw-billing-test:scratch}"
SCR="${SCRATCH:?set SCRATCH}"; W="$SCR/mon-$$"; mkdir -p "$W/bin" "$W/state"; chmod 700 "$W"
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 10485760 ] || { echo "low memory; refusing" >&2; exit 75; }
ID="bw-mon-selftest-$$"; NET="$ID-net"; PG="$ID-pg"; HOOKPID=""
cleanup(){ [ -n "$HOOKPID" ] && kill "$HOOKPID" 2>/dev/null || true; docker rm -f "$PG" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; chmod -R u+w "$W" 2>/dev/null; rm -rf "$W"; }; trap cleanup EXIT INT TERM
cat > "$W/bin/docker" <<'SH'
#!/usr/bin/env bash
case "$1" in
  exec) if [[ "$*" == *run_donation_reconciliation* ]]; then cat "$SHIM_DIR/scenario" 2>/dev/null; [ -f "$SHIM_DIR/sleep" ] && sleep "$(cat "$SHIM_DIR/sleep")"; exit "$(cat "$SHIM_DIR/rc" 2>/dev/null || echo 0)"; fi ;;
  inspect) c="${@: -1}"; cat "$SHIM_DIR/health_$c" 2>/dev/null || echo healthy ;;
esac
SH
chmod +x "$W/bin/docker"; export SHIM_DIR="$W/shim"; mkdir -p "$SHIM_DIR"
# local webhook receiver
python3 -I - "$W" <<'PY' &
import http.server, socketserver, sys, threading
W = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0)); open(W + "/hook.log", "ab").write(self.rfile.read(n) + b"\n"); self.send_response(200); self.end_headers()
    def log_message(self, *a): pass
s = socketserver.TCPServer(("127.0.0.1", 0), H); open(W + "/port", "w").write(str(s.server_address[1])); s.serve_forever()
PY
HOOKPID=$!; for i in $(seq 1 30); do [ -s "$W/port" ] && break; sleep 0.2; done; PORT="$(cat "$W/port")"
printf 'http://127.0.0.1:%s/hook\n' "$PORT" > "$W/url"; chmod 600 "$W/url"; printf 'http://127.0.0.1:%s/beat\n' "$PORT" > "$W/beat"; chmod 600 "$W/beat"; printf 'http://127.0.0.1:1/dead\n' > "$W/deadurl"; chmod 600 "$W/deadurl"
export DONATION_MONITOR_ENV=/dev/null STATE_DIR="$W/state" DOCKER="$W/bin/docker" LOGGER_CMD="tee -a $W/journal.log" NOTIFY_URL_FILE="$W/url" HEARTBEAT_URL_FILE="$W/beat" JOB_TIMEOUT=3
OK='{"event":"donation_reconcile_done","checked":3}
{"event":"donation_reconcile_job_complete","dry_run":false,"events":0,"abandoned":0,"checked":3,"applied":1,"anomalies":0,"unavailable":0,"failed":0,"refunds_resolved":0}'
ANOM='{"event":"donation_reconcile_job_complete","dry_run":false,"events":0,"abandoned":0,"checked":3,"applied":0,"anomalies":2,"unavailable":0,"failed":0,"refunds_resolved":0}'
SKIP='{"event":"donation_reconcile_skipped","reason":"razorpay_not_configured"}'
scen(){ printf '%s\n' "$1" > "$SHIM_DIR/scenario"; echo "${2:-0}" > "$SHIM_DIR/rc"; rm -f "$SHIM_DIR/sleep"; }
hooks(){ [ -f "$W/hook.log" ] && wc -l < "$W/hook.log" || echo 0; }
run(){ set +e; "$HERE/donation-reconcile-run.sh" >"$W/out" 2>&1; echo $?; set -e; }
wd(){ set +e; "$HERE/donation-watchdog.sh" >"$W/wdout" 2>&1; echo $?; set -e; }
st(){ python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["state"])' "$STATE_DIR/status.json"; }
PASS=0; FAIL=0; t(){ if [ "$2" = "$3" ]; then echo "PASS  $1"; PASS=$((PASS+1)); else echo "FAIL  $1  [expected $3 got $2]"; FAIL=$((FAIL+1)); fi; }
rm -f "$W/hook.log"
scen "$OK"; t "R1 healthy run: exit 0" "$(run)" 0; t "R1b state ok, no alert sent" "$(st)/$(hooks)" "ok/0"
scen "$SKIP"; t "R2 skipped while payments are NOT expected: exit 0, state skipped" "$(run)/$(st)" "0/skipped"
export EXPECT_ACTIVE=1; t "R2b skipped while payments ARE expected: exit 1 (job not doing its work)" "$(run)" 1; t "R2c ...and an alert was sent" "$(hooks)" 1; unset EXPECT_ACTIVE
scen "$OK"; run >/dev/null; t "R3 recovery sends a recovered notice" "$(hooks)" 2
scen "boom" 1; t "R4 job exits non-zero: exit 1" "$(run)" 1; t "R4b state failed + alert" "$(st)/$(hooks)" "failed/3"
t "R4c same failure again inside the repeat window: no second alert" "$(run >/dev/null; hooks)" 3
scen "$ANOM"; t "R5 completed with anomalies: exit 2, state discrepancies" "$(run)/$(st)" "2/discrepancies"; t "R5b state change alerts" "$(hooks)" 4
scen "$OK"; run >/dev/null
scen "$OK"; echo 10 > "$SHIM_DIR/sleep"; t "R6 job exceeding the timeout is failed (124 mapped to failure)" "$(run)/$(st)" "1/failed"; rm -f "$SHIM_DIR/sleep"
scen "hello world" 0; t "R7 exit 0 but no completion line -> failed (never trusted blindly)" "$(run)/$(st)" "1/failed"
scen "$OK"; run >/dev/null; REPEAT_MINUTES=0 scen "$ANOM"; before=$(hooks); REPEAT_MINUTES=0 run >/dev/null; REPEAT_MINUTES=0 run >/dev/null; t "R8 REPEAT_MINUTES elapsed -> alert repeats" "$(( $(hooks) - before ))" 2
scen "$OK"; run >/dev/null
NOTIFY_URL_FILE="$W/deadurl" scen "boom" 1; rc="$(NOTIFY_URL_FILE="$W/deadurl" run)"; t "R9 webhook down: exit 3 (delivery failure is visible)" "$rc" 3
t "R9b ...and the failure is recorded (notify_ok=false) and journald got the alert" "$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["notify_ok"])' "$STATE_DIR/status.json")/$(grep -c 'donation reconciliation failed' "$W/journal.log" | awk '{print ($1>0)?"journal":"none"}')" "False/journal"
b=$(hooks); scen "boom" 1; t "R9c the undelivered alert is RETRIED on the next run once the channel works" "$(run >/dev/null; echo $(( $(hooks) - b )))/$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["notify_ok"])' "$STATE_DIR/status.json")" "1/True"
scen "$OK"; run >/dev/null
unset NOTIFY_URL_FILE; scen "boom" 1; t "R10 no channel configured: exit 3 + journald only" "$(NOTIFY_URL_FILE= run)" 3; export NOTIFY_URL_FILE="$W/url"
# ---- watchdog
rm -f "$STATE_DIR"/*.json; export EXPECT_ACTIVE=0
t "W0 dark deployment, no status file, healthy containers: ALL CLEAR (exit 0)" "$(wd)" 0
export EXPECT_ACTIVE=1; b=$(hooks); t "W1 payments expected but the job never produced a status: alert, exit 1" "$(wd)" 1; t "W1b alert sent" "$(( $(hooks) - b ))" 1
t "W1c identical problem next run: de-duplicated" "$(b=$(hooks); wd >/dev/null; echo $(( $(hooks) - b )))" 0
scen "$OK"; run >/dev/null; b=$(hooks); t "W2 fresh status: clear (exit 0) with a recovery notice" "$(wd)/$(( $(hooks) - b ))" "0/1"
python3 -I - "$STATE_DIR/status.json" <<'PY'
import json,sys; p=sys.argv[1]; d=json.load(open(p)); d["finished_ts"]-=3*3600; json.dump(d,open(p,"w"))
PY
b=$(hooks); t "W3 stale status (job not executed for hours): alert" "$(wd)/$(( $(hooks) - b ))" "1/1"; grep -q "has not completed" "$W/wdout" && t "W3b message says the job has not completed" ok ok || t "W3b message" no ok
scen "$OK"; run >/dev/null; wd >/dev/null; echo unhealthy > "$SHIM_DIR/health_task-board-prod-billing-svc-2"; b=$(hooks); t "W4 an unhealthy billing replica: alert" "$(wd)/$(( $(hooks) - b ))" "1/1"; rm -f "$SHIM_DIR/health_task-board-prod-billing-svc-2"; wd >/dev/null
# ---- consistency check against a real (disposable) Postgres with 0012 applied
docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" --memory 512m --cpus 1 --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=sandbox-su postgres:17-alpine -c fsync=off >/dev/null
for i in $(seq 1 60); do [ "$(docker logs "$PG" 2>&1 | grep -c 'ready to accept connections')" -ge 2 ] && docker exec "$PG" pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec "$PG" psql -X -q -U postgres -c "CREATE ROLE billing_app LOGIN NOSUPERUSER PASSWORD 'sandbox-app'"
PYR=(docker run --rm --network "$NET" --memory 1g --cpus 2 --read-only --tmpfs /tmp:rw,size=256m --cap-drop ALL -v "$REPO:/repo:ro" -v "$HERE:/tools:ro" -w /repo/services/billing-svc -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH="/repo/services/billing-svc:$(for d in "$REPO"/services/shared/*/; do [ -f "$d/pyproject.toml" ] && printf '/repo/services/shared/%s:' "$(basename "$d")"; done)" --entrypoint python "$IMG")
"${PYR[@]}" /tools/seed_states.py seed "$PG" 5432 sandbox-su sandbox-app /repo/services/billing-svc/migrations billingdb 2>&1 | grep -c seeded >/dev/null
"${PYR[@]}" /tools/seed_states.py runner "$PG" 5432 sandbox-app /repo/services/billing-svc/migrations billingdb >/dev/null 2>&1
export PG_EXEC="/usr/bin/docker exec -i $PG psql -X -At -F| -U postgres -d billingdb"; rm -f "$STATE_DIR/watchdog.json"
t "C1 clean database (0012 applied, no donations): consistency passes" "$(wd)" 0
docker exec "$PG" psql -X -q -U postgres -d billingdb -c "INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,payment_provider,currency,gateway_order_id) VALUES (gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),5,'completed','k1','r1','razorpay_usd','USD','order_X1')"
b=$(hooks); t "C2 a donation marked paid with no Razorpay payment id: critical alert" "$(wd)/$(( $(hooks) - b ))" "1/1"; grep -q "settled_without_payment=1" "$W/wdout" && t "C2b names the failing check" ok ok || t "C2b names the failing check" no ok
unset PG_EXEC; PG_EXEC="/usr/bin/docker exec -i nonexistent-container psql" bash -c "$HERE/donation-watchdog.sh" >"$W/wdout" 2>&1 && r=0 || r=$?; t "C3 a consistency check that cannot run is itself an alert (exit != 0)" "$([ $r -ne 0 ] && echo alert)" alert
echo "--- $PASS passed, $FAIL failed"; [ "$FAIL" = 0 ]
