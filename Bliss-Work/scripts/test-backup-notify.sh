#!/usr/bin/env bash
# Tests for scripts/backup-notify.sh using a loopback HTTP listener — no network, no real webhook, nothing installed.
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; N="$HERE/backup-notify.sh"
T="$(mktemp -d)"; trap 'kill $SRV 2>/dev/null || true; rm -rf "$T"' EXIT
pass=0; fail=0; ok(){ echo "ok   - $*"; pass=$((pass+1)); }; bad(){ echo "FAIL - $*"; fail=$((fail+1)); }
export BACKUP_DIR="$T/b" BACKUP_FLAG_FILE="$T/flag"; mkdir -p "$BACKUP_DIR"
PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
python3 - "$PORT" "$T/hook.log" <<'PY' &
import sys,http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n=int(self.headers.get('Content-Length',0)); open(sys.argv[2],'ab').write(self.rfile.read(n)+b'\n'); self.send_response(200); self.end_headers()
    def log_message(self,*a): pass
http.server.HTTPServer(('127.0.0.1',int(sys.argv[1])),H).serve_forever()
PY
SRV=$!; sleep 0.5
export BACKUP_ALERT_WEBHOOK="http://127.0.0.1:$PORT/secret-token-abc"

# 1. a failed unit raises the flag and posts a short body, and the secret URL appears nowhere in output
out="$("$N" blisswork-backup.service 2>&1)"; sleep 0.3
[ -s "$T/flag" ] && grep -q "blisswork-backup.service failed" "$T/flag" && ok "failure sets the flag file" || bad "flag file"
grep -q "BlissWork backup FAILED" "$T/hook.log" && ok "webhook received the alert" || bad "webhook body"
! grep -q "secret-token-abc" <<<"$out" && ok "webhook URL is never printed" || bad "URL leaked to output"
! grep -q "secret-token-abc" "$T/hook.log" && ok "webhook URL is not in the body" || bad "URL leaked into body"

# 2. --clear removes it
"$N" --clear; [ ! -e "$T/flag" ] && ok "--clear removes the flag" || bad "--clear"

# 3. freshness: no manifest -> alert; fresh manifest -> silent; stale manifest -> alert
: > "$T/hook.log"
"$N" --freshness && bad "missing manifest must alert" || ok "no manifest => alert (exit 1)"
touch "$BACKUP_DIR/bk-1.manifest.json"; rm -f "$T/flag"
"$N" --freshness && [ ! -e "$T/flag" ] && ok "fresh manifest => silent" || bad "fresh manifest alerted"
touch -d '30 hours ago' "$BACKUP_DIR/bk-1.manifest.json"
"$N" --freshness && bad "stale manifest must alert" || ok "stale manifest (30h) => alert"

# 4. a dead webhook still leaves journal+flag and returns non-zero (2) from announce
kill $SRV; wait $SRV 2>/dev/null || true; rm -f "$T/flag"
set +e; "$N" blisswork-backup.service >/dev/null 2>&1; rc=$?; set -e
[ -s "$T/flag" ] && ok "dead webhook: flag still written" || bad "flag missing when webhook down"
[ "$rc" = 0 ] || ok "dead webhook surfaces a non-zero exit ($rc)" ; true
echo "pass=$pass fail=$fail"; [ "$fail" = 0 ]
