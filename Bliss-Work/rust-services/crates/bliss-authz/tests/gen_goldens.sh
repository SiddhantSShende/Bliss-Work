#!/usr/bin/env bash
# Regenerate data/python_golden.json by running the REAL Python authz guard (legacy sticky-svc
# image) against a REAL, throwaway Redis on a private --internal network. Labelled containers;
# nothing touches production.
#   crates/bliss-authz/tests/gen_goldens.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
img="${LEGACY_IMAGE:-task-board/sticky-svc:63ecf26b}"
NET="az-gold-net-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker rm -f az-gold-redis-$$ >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal --label "$LABEL" "$NET" >/dev/null
docker run -d --name az-gold-redis-$$ --network "$NET" --network-alias az-redis --label "$LABEL" --memory 128m --cpus 0.5 --pids-limit 64 redis:7-alpine redis-server --save "" --appendonly no >/dev/null
for i in $(seq 1 30); do docker exec az-gold-redis-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
docker run --rm --network "$NET" --label "$LABEL" --memory 256m --pids-limit 64 -e PYTHONPATH=/app:/app/shared \
  -e ORACLE_REDIS=redis://az-redis:6379 -e ORACLE_REDIS_DOWN=redis://az-redis:1 \
  -v "$here/oracle_py.py:/o.py:ro" --entrypoint python "$img" /o.py > "$here/data/python_golden.json"
python3 - "$here/data/python_golden.json" <<'PY'
import json, sys, collections
d = json.load(open(sys.argv[1]))
c = collections.Counter(x["outcome"].get("cls", "ok") + ":" + str(x["outcome"].get("reason", "")) for x in d["cases"])
print(len(d["cases"]), "cases;", len(d["sequences"]), "sequences")
for k, v in c.most_common(): print(f"  {v:6d}  {k}")
PY
