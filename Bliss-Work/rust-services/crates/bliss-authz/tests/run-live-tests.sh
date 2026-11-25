#!/usr/bin/env bash
# bliss-authz tests that need a REAL Redis (the generated-case replay against the Python golden,
# the org helpers). Throwaway Redis on a private --internal network; nothing touches production.
#   crates/bliss-authz/tests/run-live-tests.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
NET="az-test-net-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker rm -f az-test-redis-$$ >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal --label "$LABEL" "$NET" >/dev/null
docker run -d --name az-test-redis-$$ --network "$NET" --network-alias az-redis --label "$LABEL" --memory 128m --cpus 0.5 --pids-limit 64 redis:7-alpine redis-server --save "" --appendonly no >/dev/null
for i in $(seq 1 30); do docker exec az-test-redis-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
cd "$root"
# Build on the default network first (a cold cache needs the registry); the test run below is on an
# --internal network with no internet, so it runs offline against what was just fetched.
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" \
BLISS_RUN='cargo test -p bliss-authz  --locked --no-run 2>&1 | tail -n 2' tools/dev/cargo.sh
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_DOCKER_NET="$NET" \
BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3 CARGO_NET_OFFLINE=true BLISS_TEST_REDIS=redis://az-redis:6379 BLISS_TEST_REDIS_DOWN=redis://az-redis:1" \
BLISS_RUN='cargo test -p bliss-authz --locked -- --include-ignored --test-threads=1' tools/dev/cargo.sh
