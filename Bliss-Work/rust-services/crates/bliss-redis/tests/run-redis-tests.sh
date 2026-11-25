#!/usr/bin/env bash
# Run tests/live.rs against a REAL, throwaway Redis 7 (plus a second one that is `docker pause`d
# to prove the 250 ms response limit) on a private --internal network, in labelled containers.
# Nothing here touches a production container.
#
#   REDIS_IMAGE=redis:7-alpine crates/bliss-redis/tests/run-redis-tests.sh
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
REDIS_IMAGE="${REDIS_IMAGE:-redis:7-alpine}"
NET="br-test-net-$$"; LABEL="bliss.rust.parity=1"
cleanup() { docker unpause br-frozen-$$ >/dev/null 2>&1 || true; docker rm -f br-redis-$$ br-frozen-$$ >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal --label "$LABEL" "$NET" >/dev/null
for n in redis frozen; do
  docker run -d --name br-$n-$$ --network "$NET" --network-alias br-$n --label "$LABEL" --memory 128m --cpus 0.5 --pids-limit 64 "$REDIS_IMAGE" redis-server --save "" --appendonly no >/dev/null
done
for i in $(seq 1 30); do docker exec br-redis-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
for i in $(seq 1 30); do docker exec br-frozen-$$ redis-cli ping 2>/dev/null | grep -q PONG && break; sleep 0.5; done
docker pause br-frozen-$$ >/dev/null
cd "$root"
# Build on the default network first (a cold cache needs the registry); the test run below is on an
# --internal network with no internet, so it runs offline against what was just fetched.
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" \
BLISS_RUN='cargo test -p bliss-redis --test live --locked --no-run 2>&1 | tail -n 2' tools/dev/cargo.sh
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" BLISS_DOCKER_NET="$NET" \
BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3 CARGO_NET_OFFLINE=true BLISS_TEST_REDIS=redis://br-redis:6379 BLISS_TEST_REDIS_FROZEN=redis://br-frozen:6379 BLISS_TEST_REDIS_DOWN=redis://br-redis:1" \
BLISS_RUN='cargo test -p bliss-redis --test live --locked -- --ignored --test-threads=1' tools/dev/cargo.sh
