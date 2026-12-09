#!/usr/bin/env bash
# Proves the zero-downtime APPLY and ROLLBACK procedure for SI-01 on a throwaway Caddy (production image, internal Docker network):
# the config file is edited IN PLACE (same inode, as a single-file bind mount requires), `caddy reload` swaps it atomically, a
# broken edit is REFUSED with the old config still serving, and restoring the old bytes + reload is an exact rollback.
# Nothing here touches production. Run: bash docs/bug-audit-2026-12/proposals/SI-01_reload_test.sh
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; IMG="${CADDY_IMAGE:-task-board/caddy-waf:e280d680}"; PY="${PY_IMAGE:-python:3.13-slim}"
N="si01-reload-$$"; NET="$N-net"; D="$(mktemp -d)"
cleanup() { docker rm -f "$N-caddy" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; rm -rf "$D"; }
trap cleanup EXIT
docker network create --internal --subnet 10.99.78.0/24 "$NET" >/dev/null
# admin API enabled on loopback, exactly as production's healthcheck relies on
sed 's/admin off/admin localhost:2019/' "$HERE/SI-01_test_current.caddy"  > "$D/cur.caddy"
sed 's/admin off/admin localhost:2019/' "$HERE/SI-01_test_proposed.caddy" > "$D/new.caddy"
sed -i 's/trusted_proxies static 10.99.77.2/trusted_proxies static 10.99.78.2/' "$D/cur.caddy" "$D/new.caddy"
cp "$D/cur.caddy" "$D/Caddyfile"; ino0=$(stat -c %i "$D/Caddyfile")
docker run -d --name "$N-caddy" --network "$NET" --ip 10.99.78.10 -v "$D/Caddyfile:/etc/caddy/Caddyfile" "$IMG" caddy run --config /etc/caddy/Caddyfile >/dev/null
sleep 2; started0="$(docker inspect -f '{{.State.StartedAt}}' "$N-caddy")"
probe() { docker run --rm --network "$NET" --ip 10.99.78.2 "$PY" python -c "
import urllib.request
r=urllib.request.Request('http://10.99.78.10:8088/', headers={'X-Forwarded-For':'198.51.100.7'})
print(urllib.request.urlopen(r,timeout=5).read().decode())" 2>&1 | tail -1; }
pass=0; fail=0; chk() { if [ "$2" = "$3" ]; then echo "ok   - $1: $2"; pass=$((pass+1)); else echo "FAIL - $1: got '$2', want '$3'"; fail=$((fail+1)); fi; }
chk "before: upstream sees client + proxy" "$(probe)" "198.51.100.7, 10.99.78.2"
# APPLY: in-place write (cat > keeps the inode), validate inside the container, then reload
cat "$D/new.caddy" > "$D/Caddyfile"; chk "inode unchanged by in-place write" "$(stat -c %i "$D/Caddyfile")" "$ino0"
docker exec "$N-caddy" caddy validate --config /etc/caddy/Caddyfile >/dev/null 2>&1 && echo "ok   - validate passes" && pass=$((pass+1)) || { echo "FAIL - validate"; fail=$((fail+1)); }
docker exec "$N-caddy" caddy reload --config /etc/caddy/Caddyfile >/dev/null 2>&1 && echo "ok   - reload accepted" && pass=$((pass+1)) || { echo "FAIL - reload"; fail=$((fail+1)); }
chk "after reload: upstream sees the client only" "$(probe)" "198.51.100.7"
chk "container was NOT restarted" "$(docker inspect -f '{{.State.StartedAt}}' "$N-caddy")" "$started0"
# A broken edit must be refused and must leave the working config serving
cp "$D/Caddyfile" "$D/good"; echo "this is not caddyfile syntax {" >> "$D/Caddyfile"
docker exec "$N-caddy" caddy reload --config /etc/caddy/Caddyfile >/dev/null 2>&1 && { echo "FAIL - broken config was accepted"; fail=$((fail+1)); } || { echo "ok   - broken config refused by reload"; pass=$((pass+1)); }
chk "...and the previous config keeps serving" "$(probe)" "198.51.100.7"
# ROLLBACK: restore the old bytes in place + reload
cat "$D/cur.caddy" > "$D/Caddyfile"; docker exec "$N-caddy" caddy reload --config /etc/caddy/Caddyfile >/dev/null 2>&1
chk "rollback: back to the old behaviour" "$(probe)" "198.51.100.7, 10.99.78.2"
chk "still the same container, never restarted" "$(docker inspect -f '{{.State.StartedAt}}' "$N-caddy")" "$started0"
echo "pass=$pass fail=$fail"; [ "$fail" = 0 ]
