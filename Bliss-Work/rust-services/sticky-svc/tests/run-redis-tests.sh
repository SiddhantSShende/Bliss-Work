#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="sticky-redis-test-$suffix"
network="sticky-redis-test-net-$suffix"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
tools/dev/cargo.sh test -p sticky-svc --test redis --locked --no-run
docker network create --internal --label bliss.rust.sticky.redis-test=1 "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias sticky-test \
  --label bliss.rust.sticky.redis-test=1 --memory 256m --cpus 1 --pids-limit 256 \
  redis:7-alpine >/dev/null
for _ in $(seq 1 60); do
  docker exec "$name" redis-cli ping >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$name" redis-cli ping >/dev/null
export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_STICKY_REDIS=redis://sticky-test:6379/0"
tools/dev/cargo.sh test -p sticky-svc --test redis --locked -- --ignored --test-threads=1
