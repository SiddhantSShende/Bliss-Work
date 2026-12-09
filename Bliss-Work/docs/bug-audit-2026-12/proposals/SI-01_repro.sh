#!/usr/bin/env bash
# SI-01 end-to-end header reproduction on DISPOSABLE infrastructure only: a Docker `--internal` network (no route off-host), the
# production Caddy image with a prod-shaped test config, a stand-in for the shared nginx-proxy, and three client containers.
# It never contacts production, publishes no port, and removes everything it creates.
#
#   bash docs/bug-audit-2026-12/proposals/SI-01_repro.sh
#
# What it prints, per Caddy config (CURRENT = repo HEAD behaviour, PROPOSED = SI-01_caddy_xff.patch) and per nginx behaviour
# (SET = X-Forwarded-For := client address, which is what the production capture showed; APPEND = $proxy_add_x_forwarded_for):
# the X-Forwarded-For value the upstream service would receive, and the per-IP rate-limit key auth-svc derives from it
# (TRUSTED_PROXY_HOPS=1 -> the LAST entry).
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMG="${CADDY_IMAGE:-task-board/caddy-waf:e280d680}"; PY="${PY_IMAGE:-python:3.13-slim}"
N="si01-lab-$$"; NET="$N-net"; D="$(mktemp -d)"
cleanup() { docker rm -f "$N-caddy-cur" "$N-caddy-new" "$N-proxy-set" "$N-proxy-app" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; rm -rf "$D"; }
trap cleanup EXIT
docker image inspect "$IMG" >/dev/null 2>&1 || { echo "image $IMG not present locally"; exit 77; }
docker image inspect "$PY" >/dev/null 2>&1 || { echo "image $PY not present locally"; exit 77; }
docker network create --internal --subnet 10.99.77.0/24 "$NET" >/dev/null
cp "$HERE/SI-01_test_current.caddy" "$D/current.caddy"; cp "$HERE/SI-01_test_proposed.caddy" "$D/proposed.caddy"
cat > "$D/proxy.py" <<'PY'
# Stand-in for the shared nginx-proxy: forwards to Caddy and sets X-Forwarded-For either way (MODE=set|append).
import http.server, os, urllib.request
MODE=os.environ["MODE"]; DST=os.environ["DST"]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        peer=self.client_address[0]; inbound=self.headers.get("X-Forwarded-For")
        xff = peer if MODE=="set" or not inbound else inbound+", "+peer
        req=urllib.request.Request(DST, headers={"X-Forwarded-For":xff,"X-Real-IP":peer,"X-Forwarded-Proto":"https"})
        body=urllib.request.urlopen(req,timeout=5).read()
        self.send_response(200); self.end_headers(); self.wfile.write(body)
    def log_message(self,*a): pass
http.server.HTTPServer(("0.0.0.0",8080),H).serve_forever()
PY
docker run -d --name "$N-caddy-cur" --network "$NET" --ip 10.99.77.10 -v "$D/current.caddy:/etc/caddy/Caddyfile:ro" "$IMG" caddy run --config /etc/caddy/Caddyfile >/dev/null
docker run -d --name "$N-caddy-new" --network "$NET" --ip 10.99.77.11 -v "$D/proposed.caddy:/etc/caddy/Caddyfile:ro" "$IMG" caddy run --config /etc/caddy/Caddyfile >/dev/null
sleep 2
mkproxy() { # <name> <mode> <ip> <caddy-ip>
  docker run -d --name "$1" --network "$NET" --ip "$3" -e MODE="$2" -e DST="http://$4:8088/" -v "$D/proxy.py:/p.py:ro" "$PY" python /p.py >/dev/null; }
# Caddy trusts 10.99.77.2 ONLY, so each stand-in needs that address in turn: run the SET proxy as .2 against both Caddys by restarting.
get() { # <client-ip> <proxy-ip> [spoofed XFF] -> response body (the X-Forwarded-For the upstream saw)
  local hdr="{}"; [ -n "${3:-}" ] && hdr="{'X-Forwarded-For': '$3'}"
  docker run --rm --network "$NET" --ip "$1" "$PY" python -c "
import urllib.request
r=urllib.request.Request('http://$2:8080/', headers=$hdr)
print(urllib.request.urlopen(r,timeout=8).read().decode())" 2>&1 | tail -1; }
printf '%-9s %-6s %-26s %-34s %s\n' CADDY NGINX CLIENT "X-Forwarded-For upstream sees" "limiter key (last entry)"
for cfg in cur new; do
  for mode in set append; do
    docker rm -f "$N-proxy-set" "$N-proxy-app" >/dev/null 2>&1 || true
    caddyip=$([ $cfg = cur ] && echo 10.99.77.10 || echo 10.99.77.11)
    mkproxy "$N-proxy-set" "$mode" 10.99.77.2 "$caddyip"; sleep 1.2
    for c in "A 10.99.77.31" "B 10.99.77.32" "attacker(spoofs 1.2.3.4) 10.99.77.66"; do
      name="${c%% *}"; ip="${c##* }"; spoof=""; [[ "$name" == attacker* ]] && spoof="1.2.3.4"
      body="$(get "$ip" 10.99.77.2 "$spoof" || true)"; key="${body##*, }"
      printf '%-9s %-6s %-26s %-34s %s\n' "$([ $cfg = cur ] && echo CURRENT || echo PROPOSED)" "$mode" "$name($ip)" "$body" "$key"
    done
  done
done
