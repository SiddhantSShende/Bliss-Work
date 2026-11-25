#!/bin/sh
# Regenerate data/relay_golden.json by running the REAL legacy sticky-relay packages (sweep.Plan,
# emit.Messages, pins.Client, segmentio/kafka-go's Hash balancer) and Go's time.Parse over the
# corpus from gen_relay_cases.py. The legacy module is COPIED into a throwaway container (the
# source tree is mounted read-only; nothing under services/ is modified). Go modules are fetched
# from the module proxy and verified against the legacy go.sum, so this one container has network.
#   tests/gen_relay_goldens.sh
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
services="$(cd "$here/../../../services" && pwd)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
python3 "$here/gen_relay_cases.py" > "$tmp/cases.json"
docker run --rm -i --memory 2g --pids-limit 512 --cpus 2 \
  -e GOCACHE=/tmp/gc -e GOMODCACHE=/tmp/gm -e HOME=/tmp -e GOFLAGS=-mod=mod -e GOTOOLCHAIN=local \
  --tmpfs /tmp:exec,size=1g \
  -v "$services/sticky-relay:/ro/sticky-relay:ro" -v "$services/shared/kafkaauth:/ro/shared/kafkaauth:ro" \
  -v "$here/oracle_go:/oracle:ro" golang:1.26 sh -c '
    set -e
    mkdir -p /tmp/w/shared /tmp/w/sticky-relay/cmd/oracle
    cp -r /ro/shared/kafkaauth /tmp/w/shared/kafkaauth
    cp -r /ro/sticky-relay/. /tmp/w/sticky-relay/
    cp /oracle/main.go /tmp/w/sticky-relay/cmd/oracle/main.go
    cd /tmp/w/sticky-relay
    go run ./cmd/oracle' < "$tmp/cases.json" > "$tmp/out.json"
gov="$(docker run --rm golang:1.26 go version)"
kv="$(grep -E 'segmentio/kafka-go' "$services/sticky-relay/go.mod" | head -1 | tr -s ' \t' ' ')"
python3 - "$tmp" "$gov" "$kv" "$here/data/relay_golden.json" <<'PY'
import json, sys
tmp, gov, kv, out = sys.argv[1:5]
d = json.load(open(f"{tmp}/out.json")); cases = json.load(open(f"{tmp}/cases.json"))
d.update({"go": gov, "kafka_go": kv.strip(), "cases": cases})
json.dump(d, open(out, "w"), ensure_ascii=True, separators=(",", ":"))
print({k: len(v) for k, v in d.items() if isinstance(v, (list, dict))})
PY
