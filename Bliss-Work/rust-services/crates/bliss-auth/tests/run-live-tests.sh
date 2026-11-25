#!/usr/bin/env bash
# bliss-auth tests that need a REAL Redis (the replay against the real Python verify_bearer).
# Throwaway Redis on a private --internal network; nothing touches production.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
NET="au-test-net-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker rm -f au-test-redis-$$ >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal --label "$LABEL" "$NET" >/dev/null
docker run -d --name au-test-redis-$$ --network "$NET" --network-alias au-redis --label "$LABEL" --memory 128m --cpus 0.5 --pids-limit 64 redis:7-alpine redis-server --save "" --appendonly no >/dev/null
for i in $(seq 1 30); do docker exec au-test-redis-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
cd "$root"
# Build on the default network first (a cold cache needs the registry); the test run is offline.
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" \
BLISS_RUN='cargo test -p bliss-auth --locked --no-run 2>&1 | tail -n 2' tools/dev/cargo.sh
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_DOCKER_NET="$NET" \
BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3 CARGO_NET_OFFLINE=true BLISS_TEST_REDIS=redis://au-redis:6379" \
BLISS_RUN='cargo test -p bliss-auth --locked -- --include-ignored --test-threads=1 --nocapture' tools/dev/cargo.sh
