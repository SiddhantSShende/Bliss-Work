#!/usr/bin/env bash
# Regenerate data/python_golden.json by running the REAL sticky-svc `app.auth.verify_bearer`
# (PyJWT 2.13, JwksCache, httpx, authz guard) against a REAL, throwaway Redis on a private
# --internal network. Labelled containers; nothing touches production.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
img="${LEGACY_IMAGE:-task-board/sticky-svc:63ecf26b}"
NET="au-gold-net-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker rm -f au-gold-redis-$$ >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal --label "$LABEL" "$NET" >/dev/null
docker run -d --name au-gold-redis-$$ --network "$NET" --network-alias au-redis --label "$LABEL" --memory 128m --cpus 0.5 --pids-limit 64 redis:7-alpine redis-server --save "" --appendonly no >/dev/null
for i in $(seq 1 30); do docker exec au-gold-redis-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
out="$(mktemp -d)"; chmod 777 "$out"; trap 'rm -rf "$out"; cleanup' EXIT
docker run --rm --network "$NET" --label "$LABEL" --memory 512m --pids-limit 128 -e PYTHONPATH=/app:/app/shared -e ORACLE_REDIS=redis://au-redis:6379 \
  -v "$here/oracle_py.py:/o.py:ro" -v "$out:/out" --entrypoint python "$img" /o.py > /dev/null 2> "$out/stderr.txt" || { tail -20 "$out/stderr.txt"; exit 1; }
cp "$out/golden.json" "$here/data/python_golden.json"
python3 - "$here/data/python_golden.json" <<'PY'
import json, sys, collections
d = json.load(open(sys.argv[1]))
c = collections.Counter((x["outcome"].get("detail") or x["outcome"].get("exc") or "OK") for x in d["cases"])
print(len(d["cases"]), "cases")
for k, v in c.most_common(): print(f"  {v:5d}  {k}")
PY
