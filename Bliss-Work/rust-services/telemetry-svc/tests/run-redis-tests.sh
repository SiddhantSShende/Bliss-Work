#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
image="${REDIS_IMAGE:-redis:7-alpine}"
name="telemetry-redis-test-$$"
network="telemetry-redis-test-net-$$"
label="bliss.rust.telemetry.redistest=1"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" \
  BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}" \
  tools/dev/cargo.sh test -p telemetry-svc --lib --locked --no-run

docker network create --internal --label "$label" "$network" >/dev/null
docker run -d --name "$name" --network "$network" \
  --network-alias telemetry-redis-test --label "$label" \
  --memory 128m --cpus 0.5 --pids-limit 64 \
  "$image" redis-server --save "" --appendonly no >/dev/null
for _ in $(seq 1 30); do
  if docker exec "$name" redis-cli ping 2>/dev/null | grep -q PONG; then
    ready=1
    break
  fi
  sleep 0.5
done
[ "${ready:-0}" = "1" ] || {
  docker logs --tail 80 "$name" >&2 || true
  exit 1
}

BLISS_DOCKER_NET="$network" \
  BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_TELEMETRY_REDIS=redis://telemetry-redis-test:6379" \
  tools/dev/cargo.sh test -p telemetry-svc --lib --locked -- \
    --ignored interval_rate_limit_is_shared_across_redis_backed_instances
