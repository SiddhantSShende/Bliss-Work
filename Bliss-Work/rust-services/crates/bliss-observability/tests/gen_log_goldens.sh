#!/bin/sh
# Regenerate tests/data/log_golden.json from the REAL log/slog (golang:1.26) and the REAL
# structlog pipeline (the legacy sticky-svc image). Both run network-less and resource-capped.
#   LEGACY_IMAGE=task-board/sticky-svc:63ecf26b  tests/gen_log_goldens.sh
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
img="${LEGACY_IMAGE:-task-board/sticky-svc:63ecf26b}"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
python3 "$here/gen_cases.py" > "$tmp/cases.json"
docker run --rm -i --network none --memory 1g --pids-limit 256 -e GOCACHE=/tmp/gc -e HOME=/tmp \
  --tmpfs /tmp:exec,size=512m -v "$here/oracle_go:/src:ro" -w /src golang:1.26 go run /src/main.go < "$tmp/cases.json" > "$tmp/slog.json"
docker run --rm -i --network none --memory 256m --pids-limit 64 -e PYTHONPATH=/app:/app/shared \
  -v "$here/oracle_py.py:/o.py:ro" --entrypoint python "$img" /o.py < "$tmp/cases.json" > "$tmp/structlog.json"
gov="$(docker run --rm golang:1.26 go version)"
slv="$(docker run --rm --network none --entrypoint python "$img" -c 'import structlog;print(structlog.__version__)')"
python3 - "$tmp" "$gov" "$slv" "$here/data/log_golden.json" <<'PY'
import json, sys
tmp, gov, slv, out = sys.argv[1:5]
cases = json.load(open(f"{tmp}/cases.json"))
slog = {r["name"]: r["line"] for r in json.load(open(f"{tmp}/slog.json"))}
sl = {r["name"]: r.get("line") for r in json.load(open(f"{tmp}/structlog.json"))}
json.dump({"go": gov, "structlog": slv, "cases": cases, "slog": slog, "structlog_lines": sl}, open(out, "w"), ensure_ascii=True, indent=1)
print(len(cases), "cases;", len(slog), "slog lines;", sum(v is not None for v in sl.values()), "structlog lines")
PY

# Bulk float formatting: ~15,000 doubles through Python repr (json.dumps) and Go json.Marshal.
python3 "$here/gen_float_bits.py" > "$tmp/bits.json"
docker run --rm -i --network none --memory 1g --pids-limit 256 -e GOCACHE=/tmp/gc -e HOME=/tmp \
  --tmpfs /tmp:exec,size=512m -v "$here/oracle_float:/src:ro" -w /src golang:1.26 go run /src/main.go < "$tmp/bits.json" > "$tmp/gofloat.json"
docker run --rm -i --network none --memory 256m --pids-limit 64 --entrypoint python "$img" -c '
import json, struct, sys
bits = json.load(sys.stdin)
print(json.dumps([json.dumps(struct.unpack("<d", struct.pack("<Q", b))[0]) for b in bits]))' < "$tmp/bits.json" > "$tmp/pyfloat.json"
docker run --rm -i --network none --entrypoint python "$img" -c '
import json, logging, sys
names = json.load(sys.stdin)
res = {}
for n in names:
    v = getattr(logging, n.upper(), logging.INFO)
    res[n] = v if isinstance(v, int) else "NON_INT"
print(json.dumps(res))' > "$tmp/levels.json" <<'LV'
["debug","DEBUG","Info","info","warn","WARN","warning","Warning","error","ERROR","critical","CRITICAL","fatal","FATAL","notset","NOTSET","","trace","10","verbose","BASIC_FORMAT","basicConfig","raiseExceptions","getLogger"," info","info "]
LV
python3 - "$tmp" "$here/data/float_golden.json" <<'PY'
import json, sys
tmp, out = sys.argv[1:3]
bits = json.load(open(f"{tmp}/bits.json")); go = json.load(open(f"{tmp}/gofloat.json")); py = json.load(open(f"{tmp}/pyfloat.json"))
assert len(bits) == len(go) == len(py)
json.dump({"bits": [str(b) for b in bits], "go": go, "py": py, "levels": json.load(open(f"{tmp}/levels.json"))}, open(out, "w"))
print(len(bits), "float cases")
PY
