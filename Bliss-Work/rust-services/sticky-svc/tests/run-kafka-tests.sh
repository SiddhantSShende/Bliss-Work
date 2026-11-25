#!/usr/bin/env bash
# Runs sticky-svc's real Kafka/Postgres consumer test on an internal throwaway network.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
pg_name="sticky-kafka-pg-$suffix"
kafka_name="sticky-kafka-broker-$suffix"
network="sticky-kafka-net-$suffix"
label="bliss.rust.sticky.kafka-test=1"
kafka_image="${KAFKA_IMAGE:-apache/kafka:3.9.0}"
admin_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker rm -f "$pg_name" "$kafka_name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'status=$?; printf "Kafka integration setup failed at line %s (exit %s)\n" "$LINENO" "$status" >&2; docker logs --tail 80 "$kafka_name" 2>/dev/null || true' ERR

cd "$root"
tools/dev/cargo.sh test -p sticky-svc --test kafka --locked --no-run
docker network create --internal --label "$label" "$network" >/dev/null
docker run -d --name "$pg_name" --network "$network" --network-alias sticky-test \
  --label "$label" --memory 768m --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$admin_pw" -e POSTGRES_DB=sticky_test_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=64MB -c max_connections=120 >/dev/null
docker run -d --name "$kafka_name" --network "$network" --network-alias sticky-kafka \
  --label "$label" --memory 1g --cpus 1 --pids-limit 512 \
  -e KAFKA_NODE_ID=1 -e KAFKA_PROCESS_ROLES=broker,controller \
  -e KAFKA_LISTENERS=PLAINTEXT://:9092,CONTROLLER://:9093 \
  -e KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://sticky-kafka:9092 \
  -e KAFKA_CONTROLLER_LISTENER_NAMES=CONTROLLER \
  -e KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT \
  -e KAFKA_CONTROLLER_QUORUM_VOTERS=1@sticky-kafka:9093 \
  -e KAFKA_INTER_BROKER_LISTENER_NAME=PLAINTEXT \
  -e KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR=1 \
  -e KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR=1 \
  -e KAFKA_TRANSACTION_STATE_LOG_MIN_ISR=1 \
  -e KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS=0 \
  -e KAFKA_AUTO_CREATE_TOPICS_ENABLE=false \
  -e KAFKA_HEAP_OPTS="-Xmx512m -Xms256m" "$kafka_image" >/dev/null

for _ in $(seq 1 60); do
  if docker exec "$pg_name" pg_isready -U postgres >/dev/null 2>&1; then
    pg_ready=1
    break
  fi
  sleep 1
done
[ "${pg_ready:-0}" = "1" ] || {
  echo "PostgreSQL never became ready" >&2
  docker logs --tail 80 "$pg_name" >&2 || true
  exit 1
}
for _ in $(seq 1 180); do
  if docker exec "$kafka_name" /opt/kafka/bin/kafka-topics.sh \
    --bootstrap-server localhost:9092 --list >/tmp/sticky-kafka-topics-$suffix.out 2>&1 \
    && docker exec "$kafka_name" /opt/kafka/bin/kafka-broker-api-versions.sh \
      --bootstrap-server localhost:9092 >/dev/null 2>&1; then
    broker_ready=1
    break
  fi
  sleep 1
done
[ "${broker_ready:-0}" = "1" ] || {
  echo "KRaft broker metadata never became ready" >&2
  docker logs --tail 200 "$kafka_name" >&2 || true
  exit 1
}
for topic in task.events.v1 auth.events; do
  for _ in $(seq 1 60); do
    if docker exec "$kafka_name" /opt/kafka/bin/kafka-topics.sh \
      --bootstrap-server localhost:9092 --create --topic "$topic" \
      --partitions 1 --replication-factor 1 >/dev/null 2>&1; then
      break
    fi
    sleep 1
  done
  docker exec "$kafka_name" /opt/kafka/bin/kafka-topics.sh \
    --bootstrap-server localhost:9092 --describe --topic "$topic" >/dev/null
done
docker exec -i "$pg_name" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE sticky_app_test LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
GRANT CONNECT ON DATABASE sticky_test_db TO sticky_app_test;
SQL

export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_STICKY_ADMIN_URL=postgres://postgres:$admin_pw@sticky-test/sticky_test_db BLISS_TEST_STICKY_APP_URL=postgres://sticky_app_test:$app_pw@sticky-test/sticky_test_db BLISS_TEST_STICKY_KAFKA=sticky-kafka:9092"
tools/dev/cargo.sh test -p sticky-svc --test kafka --locked -- --ignored --test-threads=1
