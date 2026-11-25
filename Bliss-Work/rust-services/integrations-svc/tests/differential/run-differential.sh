#!/usr/bin/env bash
# Runs the REAL legacy Python integrations-svc image and the Rust candidate through identical
# scenarios against isolated infrastructure (real PostgreSQL + FORCE RLS, real Redis authz guard,
# real Kafka) and a TLS fake provider answering on the real provider hostnames, then diffs the
# normalised transcripts (HTTP responses, provider requests, database side effects decrypted with
# the REAL legacy Cryptor, Kafka records).
#
# NOT real-provider parity: the provider side is a mock. Real Google/Microsoft/Slack sandboxes need
# credentials that this environment does not have.
#
# Everything runs on an `--internal` network with throwaway containers labelled
# bliss.rust.integrations.diff=1. No production data, secret or traffic is touched.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
rust="$(cd "$here/../../.." && pwd)"
repo="$(cd "$rust/.." && pwd)"
suffix="$$"
net="integ-diff-net-$suffix"
label="bliss.rust.integrations.diff=1"
legacy_image="${LEGACY_IMAGE:-task-board/integrations-svc:63ecf26b}"
rust_image="${RUST_IMAGE:-integrations-svc-rust:diff}"
work="$(mktemp -d "${TMPDIR:-/tmp}/integ-diff.XXXXXX")"
out="${DIFF_OUT:-$work/out}"
mkdir -p "$out" "$work/certs" "$work/fixture"
pg_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
only="${ONLY:-}"
hosts=(oauth2.googleapis.com openidconnect.googleapis.com accounts.google.com login.microsoftonline.com graph.microsoft.com gmail.googleapis.com slack.com)
res=(--memory 512m --cpus 1 --pids-limit 512)

cleanup() {
  docker rm -f "integ-diff-svc-$suffix" "integ-diff-fake-legacy-$suffix" "integ-diff-fake-rust-$suffix" \
    "integ-diff-pg-$suffix" "integ-diff-redis-$suffix" "integ-diff-kafka-$suffix" >/dev/null 2>&1 || true
  docker network rm "$net" >/dev/null 2>&1 || true
}
trap cleanup EXIT

drun() { docker run --rm --network "$net" --label "$label" "${res[@]}" "$@"; }

echo "== certificates + JWT fixture"
# The legacy image runs as uid 10001, so the bind-mounted output dirs must be writable by it.
chmod 777 "$work/certs" "$work/fixture"
san=""; i=1; for h in "${hosts[@]}"; do san="$san,DNS:$h"; i=$((i+1)); done
docker run --rm --entrypoint sh -v "$work/certs:/certs" "$legacy_image" -c "
  set -e; cd /tmp
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out /certs/ca.pem -subj /CN=integ-diff-ca -days 2 \
    -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign -addext subjectKeyIdentifier=hash 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -keyout /certs/server.key -out server.csr -subj /CN=provider-mock 2>/dev/null
  printf 'subjectAltName=${san#,}\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n' > ext.cnf
  openssl x509 -req -in server.csr -CA /certs/ca.pem -CAkey ca.key -CAcreateserial -out /certs/server.pem -days 2 -extfile ext.cnf 2>/dev/null
  chmod 644 /certs/*"
docker run --rm --entrypoint python -v "$here:/work:ro" -v "$work/fixture:/fixture" "$legacy_image" /work/driver.py init /fixture
chmod a+rx "$work" "$work/certs" "$work/fixture"

echo "== infrastructure"
docker network create --internal --label "$label" "$net" >/dev/null
docker run -d --name "integ-diff-pg-$suffix" --network "$net" --network-alias pg --label "$label" \
  --memory 768m --cpus 2 --pids-limit 256 --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$pg_pw" postgres:17-alpine -c fsync=off -c synchronous_commit=off \
  -c full_page_writes=off -c shared_buffers=64MB -c max_connections=200 >/dev/null
docker run -d --name "integ-diff-redis-$suffix" --network "$net" --network-alias redis --label "$label" \
  --memory 128m --cpus 1 --pids-limit 128 redis:7-alpine >/dev/null
docker run -d --name "integ-diff-kafka-$suffix" --network "$net" --network-alias kafka --label "$label" \
  --memory 1g --cpus 1 --pids-limit 512 \
  -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
  -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://kafka:9092 \
  -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@kafka:9093 -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT \
  -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 \
  -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 \
  -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false -e KAFKA_HEAP_OPTS="-Xmx512m -Xms256m" apache/kafka:3.9.0 >/dev/null
for _ in $(seq 1 60); do docker exec "integ-diff-pg-$suffix" pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec "integ-diff-pg-$suffix" pg_isready -U postgres >/dev/null
for _ in $(seq 1 120); do
  docker exec "integ-diff-kafka-$suffix" /opt/kafka/bin/kafka-topics.sh --bootstrap-server kafka:9092 --list >/dev/null 2>&1 && break; sleep 1; done
topics() {
  for t in integration.events.v1 auth.events; do
    docker exec "integ-diff-kafka-$suffix" /opt/kafka/bin/kafka-topics.sh --bootstrap-server kafka:9092 --delete --topic "$t" >/dev/null 2>&1 || true
  done
  sleep 2
  for t in integration.events.v1 auth.events; do
    for _ in $(seq 1 20); do
      docker exec "integ-diff-kafka-$suffix" /opt/kafka/bin/kafka-topics.sh --bootstrap-server kafka:9092 --create --topic "$t" --partitions 3 --replication-factor 1 >/dev/null 2>&1 && break; sleep 1; done
  done
}
topics
docker exec -i "integ-diff-pg-$suffix" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE integ_app LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
CREATE DATABASE legacy_db; CREATE DATABASE rust_db;
GRANT CONNECT ON DATABASE legacy_db TO integ_app; GRANT CONNECT ON DATABASE rust_db TO integ_app;
SQL
for db in legacy_db rust_db; do
  drun -v "$here:/work:ro" -e INTEGRATIONS_DATABASE_URL="postgresql://postgres:$pg_pw@pg/$db" -w /app --entrypoint python "$legacy_image" /work/migrate.py
  docker exec -i "integ-diff-pg-$suffix" psql -v ON_ERROR_STOP=1 -U postgres -d "$db" -q <<SQL
GRANT USAGE, CREATE ON SCHEMA public TO integ_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO integ_app;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO integ_app;
SQL
done
for u in a0000000-0000-4000-8000-0000000000a1 a0000000-0000-4000-8000-0000000000a2 a0000000-0000-4000-8000-0000000000a3 b0000000-0000-4000-8000-0000000000b1; do
  docker exec "integ-diff-redis-$suffix" redis-cli set "authz:v:$u" 5 >/dev/null
done
docker exec "integ-diff-redis-$suffix" redis-cli set authz:ready 1 >/dev/null

echo "== rust candidate image"
if [ -z "${RUST_IMAGE_PREBUILT:-}" ]; then
  (cd "$rust" && BLISS_RUST_CPUS=4 BLISS_RUST_MEM=6g BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" tools/dev/cargo.sh build -p integrations-svc --offline --locked)
  ctx="$work/rustctx"; mkdir -p "$ctx"
  cp "$rust/target/debug/integrations-svc" "$ctx/integrations-svc"
  cp -r "$repo/services/integrations-svc/migrations" "$ctx/migrations"
  cat > "$ctx/Dockerfile" <<DOCKER
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libsasl2-2 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --user-group --no-create-home app && mkdir -p /app /migrations
COPY --chown=app:app integrations-svc /app/integrations-svc
COPY --chown=app:app migrations /migrations
USER app
WORKDIR /app
ENTRYPOINT ["/app/integrations-svc"]
DOCKER
  docker build -q -t "$rust_image" "$ctx" >/dev/null
fi

echo "== provider mocks"
for impl in legacy rust; do
  docker run -d --name "integ-diff-fake-$impl-$suffix" --network "$net" --network-alias "fake-$impl" --label "$label" \
    --memory 128m --cpus 1 --pids-limit 256 -v "$here:/work:ro" -v "$work/certs:/certs:ro" -v "$work/fixture:/fixture:ro" \
    python:3.13-slim python /work/fake_provider.py >/dev/null
done
sleep 2
ip_of() { docker inspect -f "{{(index .NetworkSettings.Networks \"$net\").IPAddress}}" "$1"; }

run_impl() {
  local impl="$1" image="$2" db="$3"
  local fake_ip; fake_ip="$(ip_of "integ-diff-fake-$impl-$suffix")"
  local add_hosts=(); for h in "${hosts[@]}"; do add_hosts+=(--add-host "$h:$fake_ip"); done
  topics
  echo "== $impl: start"
  docker run -d --name "integ-diff-svc-$suffix" --network "$net" --network-alias svc --label "$label" \
    --memory 1g --cpus 2 --pids-limit 512 "${add_hosts[@]}" -v "$work/certs:/certs:ro" \
    -e INTEGRATIONS_DATABASE_URL="postgresql://integ_app:$app_pw@pg/$db" -e KAFKA_BROKERS=kafka:9092 \
    -e REDIS_URL=redis://redis:6379/0 -e AUTHZ_REDIS_URL=redis://redis:6379/0 -e SLOWAPI_STORAGE_URI=redis://redis:6379/0 \
    -e JWKS_URL="http://fake-$impl:8081/.well-known/jwks.json" -e JWT_ISSUER=task-board \
    -e INTEGRATIONS_INTERNAL_TOKEN=diff-internal-token -e MESSAGING_INTERNAL_TOKEN=unused \
    -e PUBLIC_BASE_URL=https://app.diff.example -e WEB_ORIGIN=https://web.diff.example \
    -e MS_CLIENT_ID=ms-client -e MS_CLIENT_SECRET=ms-secret -e MS_TENANT=common \
    -e TB_ENV=development -e LOG_LEVEL=info -e SSL_CERT_FILE=/certs/ca.pem -e IMAGE_TAG=diff \
    "$image" >/dev/null
  for _ in $(seq 1 120); do
    docker run --rm --network "$net" --memory 64m python:3.13-slim python -c "import urllib.request,sys; sys.exit(0 if urllib.request.urlopen('http://svc:8005/readyz',timeout=2).status==200 else 1)" >/dev/null 2>&1 && break
    sleep 1
  done
  echo "== $impl: scenarios"
  drun -v "$here:/work:ro" -v "$out:/out" -e PYTHONPATH=/app -e HOME=/tmp --user "$(id -u):$(id -g)" -w /app --entrypoint python "$legacy_image" /work/driver.py run \
    "$impl" http://svc:8005 "http://fake-$impl:8081" "postgresql://postgres:$pg_pw@pg/$db" kafka:9092 "/out/$impl.json" ${only:+$only}
  if [ -z "$only" ]; then infra_phases "$impl" "$db"; else docker stop -t 15 "integ-diff-svc-$suffix" >/dev/null || true; fi
  docker logs "integ-diff-svc-$suffix" > "$out/$impl.service.log" 2>&1 || true
  docker inspect -f '{{.State.ExitCode}}' "integ-diff-svc-$suffix" > "$out/$impl.exitcode"
  docker rm -f "integ-diff-svc-$suffix" >/dev/null
}

seed_redis() {
  for u in a0000000-0000-4000-8000-0000000000a1 a0000000-0000-4000-8000-0000000000a2 a0000000-0000-4000-8000-0000000000a3 b0000000-0000-4000-8000-0000000000b1; do
    docker exec "integ-diff-redis-$suffix" redis-cli set "authz:v:$u" 5 >/dev/null
  done
  docker exec "integ-diff-redis-$suffix" redis-cli set authz:ready 1 >/dev/null
}

# Infrastructure failures against the SAME running service: Kafka outage (the outbox must buffer
# and publish exactly once after recovery), Redis outage (authz guard / rate limiter), then a
# graceful shutdown (SIGTERM) with a request still in flight.
infra_phases() {
  local impl="$1" db="$2"
  local phase_out="/out/$impl.phases.json"
  phase() {
    drun -v "$here:/work:ro" -v "$out:/out" -e PYTHONPATH=/app -e HOME=/tmp --user "$(id -u):$(id -g)" -w /app --entrypoint python "$legacy_image" /work/driver.py phase \
      "$1" "$impl" http://svc:8005 "http://fake-$impl:8081" "postgresql://postgres:$pg_pw@pg/$db" kafka:9092 "$phase_out"
  }
  echo "== $impl: kafka outage"
  phase prep
  docker stop -t 5 "integ-diff-kafka-$suffix" >/dev/null
  phase send_during_kafka_outage
  sleep 8
  docker start "integ-diff-kafka-$suffix" >/dev/null
  for _ in $(seq 1 120); do
    docker exec "integ-diff-kafka-$suffix" /opt/kafka/bin/kafka-topics.sh --bootstrap-server kafka:9092 --list >/dev/null 2>&1 && break; sleep 1; done
  phase after_kafka_recovery
  echo "== $impl: redis outage"
  docker stop -t 2 "integ-diff-redis-$suffix" >/dev/null
  phase redis_outage
  docker start "integ-diff-redis-$suffix" >/dev/null
  sleep 3; seed_redis
  phase after_redis_recovery
  echo "== $impl: graceful shutdown with a request in flight"
  phase slow_send &
  local slow_pid=$!
  sleep 1.5
  local t0; t0="$(date +%s.%N)"
  docker kill -s TERM "integ-diff-svc-$suffix" >/dev/null
  local code; code="$(docker wait "integ-diff-svc-$suffix")"
  local t1; t1="$(date +%s.%N)"
  wait "$slow_pid" || true
  python3 - "$out/$impl.phases.json" "$code" "$t0" "$t1" <<'PY'
import json, sys
path, code, t0, t1 = sys.argv[1:5]
data = json.load(open(path))
data["shutdown"] = {"exit_code": int(code), "stopped_within_10s": float(t1) - float(t0) < 10}
json.dump(data, open(path, "w"), indent=1, sort_keys=True)
PY
}

chmod 777 "$out"; rm -f "$out"/*.json "$out"/*.log "$out"/*.exitcode 2>/dev/null || true
run_impl legacy "$legacy_image" legacy_db
run_impl rust "$rust_image" rust_db

echo "== compare"
python3 "$here/compare.py" "$out/legacy.json" "$out/rust.json" "$out/report.json" | tee "$out/summary.txt" || status=$?
echo "outputs: $out"
exit "${status:-0}"
