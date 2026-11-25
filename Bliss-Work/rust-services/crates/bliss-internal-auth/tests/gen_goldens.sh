#!/bin/sh
# Regenerate data/matches_golden.json from the REAL Python `internal_token_matches` (legacy
# sticky-svc image) and the REAL Go `internalauth.Matches` (golang:1.26, stdlib only), over the
# same corpus. Network-less containers; the legacy sources are mounted read-only.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
services="$(cd "$here/../../../../services" && pwd)"
img="${LEGACY_IMAGE:-task-board/sticky-svc:63ecf26b}"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
python3 - > "$tmp/pairs.json" <<'PY'
import json, random
r = random.Random(11)
base = ["", "a", "secret", "Secret", "secret ", " secret", "s3cr3t-token-0123456789abcdef", "päss \U0001F511", "é", "é", "x" * 4096, "\x00", "a\x00b", "tok\nen", "ı", "I", "K", "K"]
pairs = [[a, b] for a in base for b in base]
for _ in range(2000):
    s = "".join(r.choice("abcXYZ019-_.é日\U0001F600 ") for _ in range(r.randint(0, 24)))
    m = list(s)
    if m and r.random() < 0.7:
        m[r.randrange(len(m))] = r.choice("abcXYZ019é")
    pairs.append([s, s] if r.random() < 0.3 else [s, "".join(m)])
json.dump(pairs, __import__("sys").stdout, ensure_ascii=True)
PY
docker run --rm -i --network none --memory 256m --pids-limit 64 -e PYTHONPATH=/app:/app/shared --entrypoint python "$img" -c '
import json, sys
from internal_auth import internal_token_matches
pairs = json.load(sys.stdin)
print(json.dumps([internal_token_matches(a, b) for a, b in pairs]))' < "$tmp/pairs.json" > "$tmp/py.json"
docker run --rm -i --network none --memory 1g --pids-limit 256 -e GOCACHE=/tmp/gc -e HOME=/tmp -e GOFLAGS=-mod=mod -e GOTOOLCHAIN=local --tmpfs /tmp:exec,size=512m \
  -v "$services/shared/internalauth:/ro/internalauth:ro" -v "$here/oracle_go:/oracle:ro" golang:1.26 sh -c '
    set -e
    mkdir -p /tmp/w/internalauth /tmp/w/oracle
    cp -r /ro/internalauth/. /tmp/w/internalauth/
    cp /oracle/main.go /tmp/w/oracle/main.go
    cd /tmp/w
    printf "module oracle\n\ngo 1.26\n\nrequire github.com/task-board/shared-internalauth v0.0.0\nreplace github.com/task-board/shared-internalauth => ../internalauth\n" > oracle/go.mod
    cd oracle && go run .' < "$tmp/pairs.json" > "$tmp/go.json"
python3 - "$tmp" "$here/data/matches_golden.json" <<'PY'
import json, sys
tmp, out = sys.argv[1:3]
pairs, py, go = (json.load(open(f"{tmp}/{n}.json")) for n in ("pairs", "py", "go"))
assert len(pairs) == len(py) == len(go)
json.dump({"pairs": pairs, "python": py, "go": go}, open(out, "w"), ensure_ascii=True, separators=(",", ":"))
print(len(pairs), "pairs;", sum(py), "true (python);", sum(go), "true (go);", "python==go:", py == go)
PY
