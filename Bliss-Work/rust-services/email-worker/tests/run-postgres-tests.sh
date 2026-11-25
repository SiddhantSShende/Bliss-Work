#!/usr/bin/env bash
# Runs email-worker's PostgreSQL tests against a private throwaway Postgres (internal network, tmpfs data,
# random passwords, labelled containers). No host port is published; nothing touches production.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="email-pg-test-$suffix"
network="email-pg-test-net-$suffix"
label="bliss.rust.email.pgtest=1"
pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
tools/dev/cargo.sh test -p email-worker --test postgres --locked --no-run
docker network create --internal --label "$label" "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias email-test \
  --label "$label" --memory 768m --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$pw" -e POSTGRES_DB=email_test_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
for _ in $(seq 1 60); do
  docker exec "$name" pg_isready -U postgres >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$name" pg_isready -U postgres >/dev/null

export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_EMAIL_URL=postgres://postgres:$pw@email-test/email_test_db"
tools/dev/cargo.sh test -p email-worker --test postgres --locked -- --ignored --test-threads=1
