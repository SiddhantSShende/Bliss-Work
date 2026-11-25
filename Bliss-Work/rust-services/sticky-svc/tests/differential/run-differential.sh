#!/usr/bin/env bash
# Runs the real FastAPI and Rust sticky-svc candidates against equivalent
# throwaway dependencies and writes a HTTP contract matrix to stdout.
# This harness never publishes production events or touches production data.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
rust="$repo/rust-services"
suffix="$$"
network="sticky-diff-net-$suffix"
pg="sticky-diff-pg-$suffix"
redis="sticky-diff-redis-$suffix"
py="sticky-diff-python-$suffix"
rs="sticky-diff-rust-$suffix"
pg_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker logs --tail 40 "$py" 2>&1 || true
  docker logs --tail 40 "$rs" 2>&1 || true
  docker rm -f "$py" "$rs" "$pg" "$redis" "sticky-diff-jwks-$suffix" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$repo"
if ! docker image inspect sticky-python-diff:phase2-check >/dev/null 2>&1; then
  docker build -f services/sticky-svc/Dockerfile -t sticky-python-diff:phase2-check .
fi
docker network create --internal --label bliss.rust.sticky.diff=1 "$network" >/dev/null
docker run -d --name "$pg" --network "$network" --network-alias sticky-diff-pg \
  --label bliss.rust.sticky.diff=1 --memory 768m --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$pg_pw" -e POSTGRES_DB=sticky_diff_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=64MB >/dev/null
docker run -d --name "$redis" --network "$network" --network-alias sticky-diff-redis \
  --label bliss.rust.sticky.diff=1 --memory 256m --cpus 1 --pids-limit 256 \
  redis:7-alpine >/dev/null
docker run -d --name "sticky-diff-jwks-$suffix" --network "$network" --network-alias sticky-diff-jwks \
  --label bliss.rust.sticky.diff=1 --memory 256m --cpus 1 --pids-limit 256 \
  -v "$here:/work:ro" sticky-python-diff:phase2-check \
  python /work/jwt_fixture_server.py >/dev/null
docker exec "$redis" redis-cli set authz:ready 1 >/dev/null
docker exec "$redis" redis-cli set authz:v:22222222-2222-4222-8222-222222222222 5 >/dev/null
for _ in $(seq 1 60); do
  docker exec "$pg" pg_isready -U postgres >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$pg" pg_isready -U postgres >/dev/null
docker exec -i "$pg" psql -v ON_ERROR_STOP=1 -U postgres -d sticky_diff_db -q <<SQL
CREATE ROLE sticky_app_diff LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
GRANT CONNECT ON DATABASE sticky_diff_db TO sticky_app_diff;
SQL

python_migrations="postgresql://postgres:${pg_pw}@sticky-diff-pg/sticky_diff_db"
# Apply the unchanged migrations once as the database owner.
docker run --rm --network "$network" --label bliss.rust.sticky.diff=1 \
  --memory 512m --cpus 1 --pids-limit 256 \
  -v "$repo:/src:ro" \
  -e STICKY_DATABASE_URL="$python_migrations" \
  -w /app sticky-python-diff:phase2-check python /src/rust-services/sticky-svc/tests/differential/migration.py

docker exec -i "$pg" psql -v ON_ERROR_STOP=1 -U postgres -d sticky_diff_db -q <<SQL
GRANT USAGE ON SCHEMA public TO sticky_app_diff;
GRANT CREATE ON SCHEMA public TO sticky_app_diff;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO sticky_app_diff;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO sticky_app_diff;
SQL

app_url="postgresql://sticky_app_diff:${app_pw}@sticky-diff-pg/sticky_diff_db"
docker run -d --name "$py" --network "$network" --network-alias sticky-python \
  --label bliss.rust.sticky.diff=1 --memory 1g --cpus 2 --pids-limit 512 \
  -e STICKY_DATABASE_URL="$app_url" \
  -e REDIS_URL="redis://sticky-diff-redis:6379/0" \
  -e SLOWAPI_STORAGE_URI="redis://sticky-diff-redis:6379/0" \
  -e AUTHZ_TEST_REDIS_URL="redis://sticky-diff-redis:6379/0" \
  -e JWKS_URL="http://sticky-diff-jwks:18081/.well-known/jwks.json" \
  -e JWT_ISSUER="task-board" \
  -e STICKY_INTERNAL_TOKEN="diff-secret" -e TB_ENV=development \
  sticky-python-diff:phase2-check sh -c 'exec python -m uvicorn app.main:app --host 0.0.0.0 --port 8008'

if ! docker image inspect sticky-svc-rust:phase4-check >/dev/null 2>&1; then
  cd "$repo"
  docker build --build-arg CARGO_BUILD_JOBS=2 -f rust-services/sticky-svc/Dockerfile -t sticky-svc-rust:phase4-check .
fi
docker run -d --name "$rs" --network "$network" --network-alias sticky-rust \
  --label bliss.rust.sticky.diff=1 --memory 512m --cpus 2 --pids-limit 512 \
  -e STICKY_DATABASE_URL="$app_url" -e STICKY_INTERNAL_TOKEN="diff-secret" \
  -e REDIS_URL="redis://sticky-diff-redis:6379/0" \
  -e AUTHZ_REDIS_URL="redis://sticky-diff-redis:6379/0" \
  -e SLOWAPI_STORAGE_URI="redis://sticky-diff-redis:6379/0" \
  -e TB_ENV=development -e KAFKA_BROKERS="127.0.0.1:1" \
  -e JWKS_URL="http://sticky-diff-jwks:18081/.well-known/jwks.json" \
  sticky-svc-rust:phase4-check

docker run --rm --network "$network" --label bliss.rust.sticky.diff=1 \
  --memory 256m --cpus 1 --pids-limit 256 \
  python:3.13-slim python -c '
import time, urllib.request
for host in ("sticky-python", "sticky-rust"):
    for _ in range(120):
        try:
            with urllib.request.urlopen(f"http://{host}:8008/healthz", timeout=2) as response:
                if response.status == 200:
                    break
        except Exception:
            pass
        time.sleep(1)
    else:
        raise SystemExit(f"{host} did not become ready")
'

docker run --rm --network "$network" --label bliss.rust.sticky.diff=1 \
  --memory 256m --cpus 1 --pids-limit 256 \
  -v "$here:/work:ro" python:3.13-slim python /work/probe.py
docker run --rm --network "$network" --label bliss.rust.sticky.diff=1 \
  --memory 256m --cpus 1 --pids-limit 256 \
  -v "$here:/work:ro" sticky-python-diff:phase2-check python /work/jwt_probe.py

