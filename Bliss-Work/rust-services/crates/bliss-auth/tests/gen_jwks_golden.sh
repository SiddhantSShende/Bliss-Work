#!/usr/bin/env bash
# Regenerate data/jwks_golden.json: the REAL `jwks_auth.JwksCache` through scripted scenarios
# (frozen clock, local HTTP stub). Network-less container; nothing touches production.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
img="${LEGACY_IMAGE:-task-board/sticky-svc:63ecf26b}"
out="$(mktemp -d)"; chmod 777 "$out"; trap 'rm -rf "$out"' EXIT
docker run --rm --network none --memory 256m --pids-limit 128 -e PYTHONPATH=/app:/app/shared \
  -v "$here/oracle_jwks_py.py:/o.py:ro" -v "$out:/out" --entrypoint python "$img" /o.py > /dev/null 2> "$out/stderr.txt" || { tail -20 "$out/stderr.txt"; exit 1; }
cp "$out/golden.json" "$here/data/jwks_golden.json"
python3 - "$here/data/jwks_golden.json" <<'PY'
import json, sys
for s in json.load(open(sys.argv[1])):
    print(s["name"]); [print("   ", st["t"], repr(st["kid"]), st["mode"], st["doc"], "x%d" % st["n"], "->", st["results"], "fetches", st["fetches"]) for st in s["steps"]]
PY
